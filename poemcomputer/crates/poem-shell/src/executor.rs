//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：executor.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{SandboxExecutionOptions, ShellError, ShellKind, ShellOutput, ShellRequest};
use encoding_rs::GBK;
use poem_i18n::{t, t_with_params};
use poem_permission::{
    PathGuard, PermissionEffect, PermissionOperation, PermissionPolicy, path_guard::normalize_path,
};
use poem_sandbox::{
    NetworkAccessLevel, SandboxCancellationToken, SandboxError, SandboxManager, SandboxPolicy,
};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::RwLock;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const MIN_DEFAULT_MAX_CONCURRENT_SHELLS: usize = 32;
const MAX_CONCURRENT_SHELLS: usize = 128;
const DEFAULT_SHELL_QUEUE_TIMEOUT: Duration = Duration::from_secs(120);

fn default_max_concurrent_shells() -> usize {
    std::thread::available_parallelism()
        .map(|parallelism| parallelism.get().saturating_mul(8))
        .unwrap_or(MIN_DEFAULT_MAX_CONCURRENT_SHELLS)
        .clamp(MIN_DEFAULT_MAX_CONCURRENT_SHELLS, MAX_CONCURRENT_SHELLS)
}

fn shell_process_budget() -> Arc<tokio::sync::Semaphore> {
    static BUDGET: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    Arc::clone(BUDGET.get_or_init(|| {
        let capacity = std::env::var("POEM_MAX_CONCURRENT_SHELLS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| (1..=MAX_CONCURRENT_SHELLS).contains(value))
            .unwrap_or_else(default_max_concurrent_shells);
        Arc::new(tokio::sync::Semaphore::new(capacity))
    }))
}

fn shell_queue_timeout() -> Duration {
    static TIMEOUT: OnceLock<Duration> = OnceLock::new();
    *TIMEOUT.get_or_init(|| {
        std::env::var("POEM_SHELL_QUEUE_TIMEOUT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| (100..=600_000).contains(value))
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_SHELL_QUEUE_TIMEOUT)
    })
}

async fn acquire_shell_process_permit(
    request: &ShellRequest,
) -> Result<tokio::sync::OwnedSemaphorePermit, ShellError> {
    if request.cancelled
        || request
            .cancellation_token
            .as_ref()
            .is_some_and(crate::ShellCancellationToken::is_cancelled)
    {
        return Err(ShellError::Cancelled);
    }
    let cancellation = request.cancellation_token.clone();
    let budget = shell_process_budget();
    let acquire = async move {
        loop {
            if cancellation
                .as_ref()
                .is_some_and(crate::ShellCancellationToken::is_cancelled)
            {
                return Err(ShellError::Cancelled);
            }
            tokio::select! {
                permit = Arc::clone(&budget).acquire_owned() => {
                    return permit
                        .map_err(|_| ShellError::InvalidInput {
                            reason: t("shell.globalBudgetClosed"),
                        });
                }
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    };
    tokio::time::timeout(shell_queue_timeout(), acquire)
        .await
        .map_err(|_| ShellError::TimedOut)?
}

/// Inspect executable positions rather than matching words in grep/log arguments.
/// This is a risk heuristic; permissions and OS isolation remain authoritative.
/// `rm`/`chmod`/`chown` 的参数是否表示**递归**：`--recursive`，或短选项组里含 `r`/`R`（`-rf`、`-Rf`、`-fR`）。
/// `-R` 与 `-r` 在 GNU/BSD 的这三个命令里完全等价，只认小写 `r` 会让 `rm -Rf /` 漏过。
fn has_recursive_flag(args: &[&str]) -> bool {
    args.iter().any(|arg| {
        *arg == "--recursive"
            || arg.starts_with('-')
                && !arg.starts_with("--")
                && arg.chars().any(|c| c == 'r' || c == 'R')
    })
}

/// 参数是否指向文件系统根：`/`、`//`、`///…`、`/.`、`/..`、`/./`、`/*`，以及它们带尾部斜杠的写法。
/// 这些写法在内核里解析到同一个目录，只拦字面 `/` 会被 `//`、`/./` 轻易避开。
/// **只收指向根本身或根下全部内容的写法**：`/home`、`/etc` 这类具体目录不在内（那是否合理取决于上下文，
/// 硬拒绝不能替用户做这个判断）。
fn is_filesystem_root_argument(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('/') else {
        return false;
    };
    // 折叠掉空段、`.` 与 `..`（`..` 在根下仍然是根）；`*` 表示"根下全部内容"，同样算根。
    // 出现任何具体目录名（`home`、`etc`）就不是根本身。
    rest.split('/')
        .all(|segment| matches!(segment, "" | "." | ".." | "*"))
}

/// 参数是否恰好是**当前用户主目录本身**：`~`、`~/`、`$HOME`、`${HOME}`、`$HOME/`。
/// 只收主目录本身，**不收** `~/project/build` 这类子路径（那是正常清理）。
///
/// 注意入口 `is_dangerous_command` 会先把整条命令 `to_lowercase()`，所以这里收到的是 `$home`；
/// 同时也接受大写，让这个函数单独调用时行为一致。shell 里 `$home` 与 `$HOME` 是不同变量，
/// 小写写法本身并不指向主目录，但这里无法区分（输入已被小写化），按"可能是主目录"处理是保守的方向。
fn is_home_directory_argument(arg: &str) -> bool {
    let trimmed = arg.trim_end_matches('/');
    matches!(trimmed, "~" | "$HOME" | "${HOME}" | "$home" | "${home}")
}

/// Normalize Bash ANSI-C quoted words (`$'...'`) before the conservative
/// destructive-command classifier tokenizes arguments. Bash expands these
/// escapes before executing the command, while the lightweight shell parser
/// otherwise sees the literal `$` and can miss a root path such as `$'\x2f'`.
///
/// Complex or invalid forms fail closed. The returned text is only used for
/// classification; the actual command sent to Bash is never rewritten.
fn normalize_bash_ansi_c_quotes(command: &str) -> Option<String> {
    let bytes = command.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() {
            output.extend_from_slice(&bytes[index..=index + 1]);
            index += 2;
            continue;
        }
        if bytes.get(index..index + 2) != Some(b"$'") {
            output.push(bytes[index]);
            index += 1;
            continue;
        }

        index += 2;
        let mut decoded = Vec::new();
        let mut closed = false;
        while index < bytes.len() {
            let byte = bytes[index];
            index += 1;
            if byte == b'\'' {
                closed = true;
                break;
            }
            if byte != b'\\' {
                decoded.push(byte);
                continue;
            }
            let Some(&escaped) = bytes.get(index) else {
                return None;
            };
            index += 1;
            match escaped {
                b'a' => decoded.push(0x07),
                b'b' => decoded.push(0x08),
                b'e' | b'E' => decoded.push(0x1b),
                b'f' => decoded.push(0x0c),
                b'n' => decoded.push(b'\n'),
                b'r' => decoded.push(b'\r'),
                b't' => decoded.push(b'\t'),
                b'v' => decoded.push(0x0b),
                b'\\' | b'\'' | b'"' | b'?' => decoded.push(escaped),
                b'\n' => {}
                b'x' => {
                    let start = index;
                    while index < bytes.len()
                        && index - start < 2
                        && bytes[index].is_ascii_hexdigit()
                    {
                        index += 1;
                    }
                    if start == index {
                        decoded.push(b'x');
                    } else {
                        let value =
                            u8::from_str_radix(std::str::from_utf8(&bytes[start..index]).ok()?, 16)
                                .ok()?;
                        decoded.push(value);
                    }
                }
                b'0'..=b'7' => {
                    let start = index - 1;
                    while index < bytes.len()
                        && index - start < 3
                        && (b'0'..=b'7').contains(&bytes[index])
                    {
                        index += 1;
                    }
                    let value =
                        u16::from_str_radix(std::str::from_utf8(&bytes[start..index]).ok()?, 8)
                            .ok()?;
                    decoded.push(value as u8);
                }
                b'u' | b'U' => {
                    let digits = if escaped == b'u' { 4 } else { 8 };
                    let end = index.checked_add(digits)?;
                    let hex = bytes.get(index..end)?;
                    if !hex.iter().all(u8::is_ascii_hexdigit) {
                        return None;
                    }
                    let value = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
                    let ch = char::from_u32(value)?;
                    let mut encoded = [0; 4];
                    decoded.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
                    index = end;
                }
                other => {
                    // Bash preserves an unrecognized backslash escape.
                    decoded.push(b'\\');
                    decoded.push(other);
                }
            }
        }
        if !closed {
            return None;
        }
        let decoded = std::str::from_utf8(&decoded).ok()?;
        // The downstream parser handles ordinary single-quoted words. A
        // literal quote needs full shell-word parsing, so reject it here.
        if decoded.contains('\'') {
            return None;
        }
        output.push(b'\'');
        output.extend_from_slice(decoded.as_bytes());
        output.push(b'\'');
    }
    String::from_utf8(output).ok()
}

fn is_dangerous_bash_command(command: &str) -> bool {
    let Some(command) = normalize_bash_ansi_c_quotes(command) else {
        return true;
    };
    let command = command.to_lowercase();
    let command = command.as_str();
    let compact = command.split_whitespace().collect::<String>();
    if compact.contains(":(){:|:&};:") {
        return true;
    }
    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut quote = None;
    let mut escaped = false;
    for ch in command.chars() {
        if escaped {
            segment.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            segment.push(ch);
            escaped = true;
            continue;
        }
        if matches!(ch, '\'' | '"') {
            if quote == Some(ch) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(ch);
            }
        }
        if quote.is_none() && matches!(ch, ';' | '|' | '&' | '\n' | '(' | ')') {
            segments.push(std::mem::take(&mut segment));
        } else {
            segment.push(ch);
        }
    }
    segments.push(segment);
    segments.iter().any(|segment| {
        let normalized = segment.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.contains("> /dev/sda") || normalized.contains(">/dev/sda") {
            return true;
        }
        let parsed = crate::parser::ShellParser::parse(segment);
        let mut tokens =
            std::iter::once(parsed.command.as_str()).chain(parsed.args.iter().map(String::as_str));
        let mut executable = tokens.next().unwrap_or_default();
        // Common wrappers retain the underlying executable's risk.
        while matches!(executable, "sudo" | "env" | "command" | "exec" | "nohup") {
            executable = tokens
                .find(|word| !word.starts_with('-') && !word.contains('='))
                .unwrap_or_default();
        }
        let executable = executable.rsplit('/').next().unwrap_or(executable);
        let args = tokens.collect::<Vec<_>>();
        match executable {
            "shutdown" | "reboot" | "halt" | "poweroff" | "mkfs" => true,
            name if name.starts_with("mkfs.") => true,
            "dd" => args.iter().any(|arg| arg.starts_with("if=")),
            "rm" => {
                has_recursive_flag(&args)
                    && args.iter().any(|arg| {
                        is_filesystem_root_argument(arg) || is_home_directory_argument(arg)
                    })
            }
            "chmod" => {
                args.contains(&"777")
                    && has_recursive_flag(&args)
                    && args.iter().any(|arg| is_filesystem_root_argument(arg))
            }
            // 递归改变根目录的所有者：和 `chmod -R 777 /` 同类，没有合法场景。
            "chown" | "chgrp" => {
                has_recursive_flag(&args) && args.iter().any(|arg| is_filesystem_root_argument(arg))
            }
            // `find / -delete`：对整个根执行删除动作。只拦"起点是根"且带删除动作的写法；
            // `find . -delete` 在项目里是正常清理，不拦。
            "find" => {
                args.iter()
                    .take_while(|arg| !arg.starts_with('-') && !matches!(**arg, "(" | "!"))
                    .any(|arg| is_filesystem_root_argument(arg))
                    && args.iter().any(|arg| *arg == "-delete")
            }
            "mv" => args.contains(&"/*"),
            _ => false,
        }
    })
}

/// 危险命令模式列表（PowerShell）。
///
/// 包含常见的注入和危险命令模式，用于命令注入保护。
const POWERSHELL_DANGEROUS_PATTERNS: &[&str] = &[
    "Format-Volume",
    "Clear-Disk",
    "Initialize-Disk",
    "Reset-ComputerMachinePassword",
    "Stop-Computer",
    "Restart-Computer",
    "Invoke-Expression",
    "IEX",
    "New-ItemProperty",
    "Set-ItemProperty",
    "Remove-ItemProperty",
    "Remove-Partition",
    "Remove-Volume",
    "Remove-VMSnapshot",
    "Remove-VM",
    "Unregister-ScheduledTask",
    "Disable-ComputerRestore",
    "Set-ExecutionPolicy",
    "Clear-RecycleBin",
];

/// PowerShell 删除命令和别名。
const POWERSHELL_REMOVE_COMMANDS: &[&str] =
    &["remove-item", "rm", "del", "erase", "rd", "rmdir", "ri"];

/// PowerShell 破坏性删除参数。
const POWERSHELL_DESTRUCTIVE_REMOVE_FLAGS: &[&str] =
    &["-recurse", "-r", "-force", "-fo", "-confirm:$false"];

/// 检测命令是否包含危险模式。
///
/// `command` 是待检测的命令；`shell` 是 shell 类型；返回值为 true 表示命令可能危险。
/// 该函数只做字符串匹配，不执行命令。
fn is_dangerous_command(command: &str, shell: ShellKind) -> bool {
    let lower = command.to_lowercase();
    if matches!(shell, ShellKind::Bash | ShellKind::System) {
        return is_dangerous_bash_command(command);
    }
    let patterns = POWERSHELL_DANGEROUS_PATTERNS;
    let matches_pattern = patterns
        .iter()
        .any(|pattern| lower.contains(&pattern.to_lowercase()));
    matches_pattern
        || matches!(shell, ShellKind::PowerShell | ShellKind::Cmd)
            && is_dangerous_powershell_removal(&lower)
}

/// 从 shell 命令中提取形似路径的 token（粗粒度，用于 deny 策略检查）。
///
/// 只保留含路径分隔符或以 `.` 开头的 token，避免把普通参数误判成路径。
fn command_path_tokens(command: &str) -> Vec<String> {
    command
        .split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    ';' | '|' | '&' | '(' | ')' | '<' | '>' | '"' | '\'' | '`' | ','
                )
        })
        .map(str::trim)
        .filter(|token| {
            !token.is_empty()
                && (token.contains('/') || token.contains('\\') || token.starts_with('.'))
        })
        .map(ToString::to_string)
        .collect()
}

/// 纯词法规范化路径（折叠 `.` 与 `..`），不访问文件系统。
fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn effective_shell_kind(requested: ShellKind, program: &Path) -> ShellKind {
    if !cfg!(windows) {
        return requested;
    }
    let name = program.to_string_lossy().to_ascii_lowercase();
    if name.ends_with("bash.exe") || name.ends_with("wsl.exe") {
        ShellKind::Bash
    } else if name.ends_with("cmd.exe") {
        ShellKind::Cmd
    } else if name.ends_with("powershell.exe") || name.ends_with("pwsh.exe") || name == "pwsh" {
        ShellKind::PowerShell
    } else {
        requested
    }
}

/// 检测 PowerShell 高风险删除命令。
///
/// 对齐 TS permission 逻辑的保守边界：只在删除命令/别名同时带有递归或强制类参数，
/// 或明显指向 Windows 根目录、系统目录、用户目录时拦截；普通 `Remove-Item file.txt`
/// 保持为权限层处理。
fn is_dangerous_powershell_removal(lower_command: &str) -> bool {
    let normalized = lower_command.replace('`', "");
    let starts_with_remove = POWERSHELL_REMOVE_COMMANDS.iter().any(|command| {
        normalized == *command
            || normalized.starts_with(&format!("{command} "))
            || normalized.starts_with(&format!("{command}\t"))
    });
    if !starts_with_remove {
        return false;
    }

    let has_destructive_flag = POWERSHELL_DESTRUCTIVE_REMOVE_FLAGS
        .iter()
        .any(|flag| normalized.contains(flag));
    // 旧实现对目标做**子串**匹配：`c:\` 出现在任何 C 盘路径里，于是用户在 C 盘项目里清理
    // `C:\Users\me\project\build` 也会被拒绝（生产路径上的误拦）。现在只有**参数本身就是**
    // 盘符根、系统目录或主目录时才算危险目标。
    let has_dangerous_target = powershell_arguments_target_a_dangerous_location(&normalized);

    has_destructive_flag && has_dangerous_target
}

/// 去掉 PowerShell 参数两端的引号与结尾的路径分隔符，便于与已知危险位置比较。
fn powershell_normalize_argument(argument: &str) -> String {
    argument
        .trim_matches(|c| c == '\'' || c == '"')
        .trim_end_matches(['\\', '/'])
        .to_string()
}

/// 去掉表示“该目录下全部内容”的末尾通配符，避免 `C:\Windows\*`、`D:\*` 绕过根目录检查。
fn powershell_without_terminal_wildcard(argument: &str) -> &str {
    argument
        .strip_suffix("\\*")
        .or_else(|| argument.strip_suffix("/*"))
        .unwrap_or(argument)
}

/// 参数是否是**盘符根**：`d:`、`d:\`、`d:/`、`d:\*`、`d:/*`（任意盘符，不再只认 `c:`）。
fn is_drive_root_argument(argument: &str) -> bool {
    let bytes = argument.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    // 盘符后面只允许：空、分隔符、`*`（根下全部内容）。出现任何具体目录名就不是根本身。
    argument[2..]
        .split(['\\', '/'])
        .all(|segment| matches!(segment, "" | "*"))
}

/// 任意盘符下 Windows 系统目录本身均视为危险目标。
fn is_windows_directory_argument(argument: &str) -> bool {
    let bytes = argument.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(&argument[2..], "\\windows" | "/windows")
}

/// 参数是否恰好是 **`<盘符>:\Users\<某个用户名>`**（用户主目录本身，深度恰为两层）。
///
/// `C:\Users\alice` 是主目录，递归强删它是灾难性的（既有测试 `powershell_high_risk_removal_matrix`
/// 明确要求拦下 `rm -r -fo C:\Users\alice`）；而 `C:\Users\alice\project\build` 是正常清理，
/// 不能因为路径以 `c:\users` 开头就拦。`Public`、`Default` 等共享目录同样按"主目录本身"处理，
/// 这是保守的方向。
fn is_user_profile_directory_argument(argument: &str) -> bool {
    let bytes = argument.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    let segments: Vec<&str> = argument[2..]
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .collect();
    matches!(segments.as_slice(), [users, name] if *users == "users" && !name.is_empty() && *name != "*")
}

/// 参数是否指向危险位置：任意盘符根、Windows 目录、用户主目录/用户配置目录。
/// 只看**整个参数**，不在命令字符串里做子串搜索。
fn powershell_arguments_target_a_dangerous_location(normalized_command: &str) -> bool {
    normalized_command
        .split_whitespace()
        .skip(1) // 命令名本身
        .filter(|argument| !argument.starts_with('-'))
        .any(|argument| {
            let argument = powershell_without_terminal_wildcard(argument);
            let argument = powershell_normalize_argument(argument);
            if argument.is_empty() {
                return false;
            }
            is_drive_root_argument(&argument)
                || is_user_profile_directory_argument(&argument)
                || is_windows_directory_argument(&argument)
                || argument == "~"
                || argument == "$home"
                || argument == "$env:userprofile"
                || argument == "$env:appdata"
                || argument == "$env:windir"
                || argument == "$env:systemroot"
                || argument == "\\windows"
                || argument == "c:\\windows"
                || argument == "c:/windows"
        })
}

/// 终止进程树。
///
/// `pid` 是进程 ID；`shell` 是 shell 类型。
/// 在 Windows 上使用 `taskkill /F /T /PID` 终止进程树，
/// 在 Unix 上使用 `kill -TERM -pid` 终止进程组。
/// 该函数尽力而为，不保证所有子进程都被终止。
pub async fn kill_process_tree(pid: u32, shell: ShellKind) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = shell;
        // Windows: 使用 taskkill /F /T /PID 终止进程树
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    #[cfg(not(windows))]
    {
        let _ = shell;
        let process_group = -(pid as i32);
        unsafe {
            let _ = libc::kill(process_group, libc::SIGTERM);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        unsafe {
            if libc::kill(process_group, 0) == 0 {
                let _ = libc::kill(process_group, libc::SIGKILL);
            }
        }
    }
}

/// 同步上下文中终止进程树。
///
/// 该函数用于同步工具入口（例如 TaskStop）复用 shell crate 的平台 kill 逻辑。
/// 在 tokio runtime 内部时，使用独立线程执行以避免阻塞当前工作线程。
pub fn blocking_kill_process_tree(pid: u32, shell: ShellKind) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = shell;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = shell;
        let process_group = -(pid as i32);
        unsafe {
            let _ = libc::kill(process_group, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(200));
        unsafe {
            if libc::kill(process_group, 0) == 0 {
                let _ = libc::kill(process_group, libc::SIGKILL);
            }
        }
    }
}

#[cfg(unix)]
fn configure_process_tree(command: &mut Command) {
    command.process_group(0);
}

#[cfg(not(unix))]
fn configure_process_tree(_command: &mut Command) {}

fn spawned_child_pid(child: &tokio::process::Child) -> Result<u32, ShellError> {
    child
        .id()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| ShellError::Io {
            context: t("shell.spawnedNoValidPid"),
            source: std::io::Error::other("spawned child has no process id"),
        })
}

/// 按旧版 TypeScript `formatDuration()` 规则格式化持续时间。
///
/// `duration` 是需要展示给用户的持续时间；返回值用于超时 stderr 前缀。
/// 该函数只实现 Shell 超时路径需要的默认选项，不处理隐藏零值或只显示最高位。
fn format_duration_like_ts(duration: Duration) -> String {
    let ms = duration.as_millis();
    if ms < 60_000 {
        if ms == 0 {
            return "0s".to_string();
        }
        return format!("{}s", ms / 1000);
    }

    let mut days = ms / 86_400_000;
    let mut hours = (ms % 86_400_000) / 3_600_000;
    let mut minutes = (ms % 3_600_000) / 60_000;
    let mut seconds = ((ms % 60_000) + 500) / 1000;

    if seconds == 60 {
        seconds = 0;
        minutes += 1;
    }
    if minutes == 60 {
        minutes = 0;
        hours += 1;
    }
    if hours == 24 {
        hours = 0;
        days += 1;
    }

    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// 构造旧版 ShellCommand 超时后的执行结果。
///
/// 旧版不会把普通前台超时作为 pre-spawn 错误抛给工具层，而是返回
/// `code = 143`，并在 stderr 前置 `Command timed out after ...`。
fn timeout_output(
    timeout: Duration,
    stdout: String,
    stderr: String,
    duration_ms: u64,
) -> ShellOutput {
    let timeout_message = format!(
        "Command timed out after {}",
        format_duration_like_ts(timeout)
    );
    let stderr = if stderr.is_empty() {
        timeout_message
    } else {
        format!("{timeout_message} {stderr}")
    };
    ShellOutput {
        exit_code: Some(143),
        stdout,
        stderr,
        timed_out: true,
        duration_ms,
    }
}

/// 解码指定 shell 的 stdout/stderr 原始字节。
///
/// `shell` 决定是否启用 PowerShell UTF-16LE 兼容解码；普通 shell 使用 UTF-8 lossy。
#[cfg_attr(windows, allow(dead_code))]
fn decode_shell_output(shell: ShellKind, bytes: &[u8]) -> String {
    match shell {
        ShellKind::PowerShell => decode_power_shell_output(bytes),
        ShellKind::Cmd => decode_windows_native_output(bytes),
        _ => String::from_utf8_lossy(bytes).to_string(),
    }
}

/// 解码 Windows 原生程序（cmd.exe 等）输出。
///
/// 中文 Windows 上 cmd 默认输出 CP936/GBK；合法 UTF-8 保持不变，否则按 GBK 解码，
/// 避免中文错误信息变成乱码。
#[cfg_attr(not(windows), allow(dead_code))]
fn decode_windows_native_output(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => GBK.decode(bytes).0.into_owned(),
    }
}

/// 解码外部进程（钩子、子命令等）的原始输出。
///
/// 合法 UTF-8 原样保留；否则按 GBK 解码，避免中文 Windows 上的命令错误信息变成乱码。
/// 非 Windows 平台输出本就是 UTF-8，保持 lossy 解码即可。
pub fn decode_process_output(bytes: &[u8]) -> String {
    #[cfg(windows)]
    {
        decode_windows_native_output(bytes)
    }
    #[cfg(not(windows))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// 解码 PowerShell 输出。
///
/// `bytes` 是原始字节；返回值是解码后的字符串。
/// PowerShell 默认使用 UTF-16LE 编码，需要特殊处理。
#[cfg_attr(windows, allow(dead_code))]
fn decode_power_shell_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    // BOM 标记：UTF-16LE
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let utf16: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&utf16);
    }

    // PowerShell 7 / redirected output can already be UTF-8. Prefer valid UTF-8
    // unless the byte pattern is very likely UTF-16LE.
    if !looks_like_utf16le(bytes) {
        if let Ok(text) = std::str::from_utf8(bytes) {
            // Preserve valid text; CJK code points can coincidentally encode
            // ASCII in their UTF-16 bytes without being corrupted output.
            return text.to_owned();
        }
    }

    // Try the active Chinese Windows code page before the BOM-less UTF-16
    // heuristic. GBK byte pairs are also valid UTF-16 code units, so doing
    // this after the UTF-16 branch would turn Chinese error text into garbage.
    if !bytes.contains(&0) {
        let (decoded, _, had_errors) = GBK.decode(bytes);
        if !had_errors {
            return decoded.into_owned();
        }
    }

    if bytes.len() >= 2 {
        let utf16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        if let Ok(s) = String::from_utf16(&utf16) {
            return repair_utf16le_mojibake(&s);
        }
    }

    repair_utf16le_mojibake(&String::from_utf8_lossy(bytes))
}

/// Make PowerShell's output encoding deterministic and fix the common nested
/// `powershell.exe -Command "... \"..."` form emitted by command generators.
/// The command is still passed as one structured process argument; this only
/// changes PowerShell source syntax, not Windows process argument quoting.
///
/// 包装后的脚本使用 `$ErrorActionPreference = 'Stop'`，把非终止错误转为终止错误；
/// 最后根据 `$?` 与 `$LASTEXITCODE` 显式退出，使错误输出不会伪装成退出码 0。
fn prepare_powershell_command(command: &str) -> String {
    let mut command = command.to_string();
    if command.to_ascii_lowercase().contains("powershell")
        && command.to_ascii_lowercase().contains("-command")
        && command.contains("\\\"")
    {
        command = command.replace("\\\"", "`\"");
    }
    // 用户命令独占一行，避免以行注释结尾时吞掉后续的退出逻辑。
    // 原生程序的非零 $LASTEXITCODE 优先，其次才是 cmdlet 的 $? 失败。
    format!(
        "$ErrorActionPreference = 'Stop'; $OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::OutputEncoding = $OutputEncoding; [Console]::InputEncoding = $OutputEncoding; $PSDefaultParameterValues['Out-File:Encoding'] = 'utf8'; try {{ & {{\n{}\n}} | Out-Default; if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; if (-not $?) {{ exit 1 }}; exit 0 }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}",
        command
    )
}

/// Windows PowerShell probes the volume root when normalizing its initial
/// location. An AppContainer need only access the workspace, so use a provider
/// drive rooted there rather than granting access to ancestor directories.
fn prepare_sandboxed_powershell_command(command: &str, cwd: &Path) -> String {
    let root = cwd.to_string_lossy().replace('\'', "''");
    prepare_powershell_command(&format!(
        "New-PSDrive -Name PoemWorkspace -PSProvider FileSystem -Root '{root}' -ErrorAction Stop | Out-Null; Set-Location -LiteralPath 'PoemWorkspace:\\' -ErrorAction Stop;\n{command}"
    ))
}

/// 规整传给 shell 的工作目录。
///
/// 去掉 PowerShell 提供程序限定前缀（如 `Microsoft.PowerShell.Core\FileSystem::C:\repo`）
/// 以及 Windows `\\?\` / `\\?\UNC\` verbatim 前缀，得到普通文件系统路径。
fn normalize_shell_cwd(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let mut value: &str = &text;
    for prefix in [
        r"Microsoft.PowerShell.Core\FileSystem::",
        "Microsoft.PowerShell.Core/FileSystem::",
        "FileSystem::",
    ] {
        if let Some(rest) = strip_prefix_ignore_ascii_case(value, prefix) {
            value = rest;
            break;
        }
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(value, r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    PathBuf::from(value)
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

/// 将后台任务直接写入的 PowerShell 原始输出转换成 UTF-8 文本。
///
/// `execute_to_file` 为了支持任务运行期间读取输出而让子进程直接写文件，
/// 因此不会经过 `decode_shell_output`。进程结束后再规范化一次，确保 GUI
/// 和模型从持久化文件读取时不会遇到 CP936/UTF-16 原始字节。
fn normalize_powershell_output_file(path: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(path)?;
    let text = decode_power_shell_output(&bytes);
    std::fs::write(path, text.as_bytes())
}

#[cfg_attr(windows, allow(dead_code))]
fn looks_like_utf16le(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return false;
    }

    let even_nuls = bytes.iter().step_by(2).filter(|byte| **byte == 0).count();
    let odd_nuls = bytes
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|byte| **byte == 0)
        .count();
    let pairs = bytes.len() / 2;
    if odd_nuls * 3 >= pairs || even_nuls * 3 >= pairs {
        return true;
    }

    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let printable = units
        .iter()
        .filter(|unit| {
            let value = **unit;
            matches!(value, 0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD)
        })
        .count();
    let ascii_low = units
        .iter()
        .filter(|unit| matches!(**unit, 0x09 | 0x0A | 0x0D | 0x20..=0x7E))
        .count();
    printable * 100 >= units.len() * 90 && ascii_low * 100 >= units.len() * 45
}

#[cfg_attr(windows, allow(dead_code))]
fn repair_utf16le_mojibake(text: &str) -> String {
    if !looks_like_utf16le_mojibake(text) {
        return text.to_string();
    }

    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let value = ch as u32;
        if value > u16::MAX as u32 {
            return text.to_string();
        }
        bytes.extend_from_slice(&(value as u16).to_le_bytes());
    }

    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

#[cfg_attr(windows, allow(dead_code))]
fn looks_like_utf16le_mojibake(text: &str) -> bool {
    let mut total = 0usize;
    let mut suspicious = 0usize;
    let mut ascii = 0usize;
    for ch in text.chars() {
        total += 1;
        if ch.is_ascii() {
            ascii += 1;
            continue;
        }
        let value = ch as u32;
        if (0x2500..=0x9FFF).contains(&value) || (0xE000..=0xF8FF).contains(&value) {
            suspicious += 1;
        }
    }
    total >= 4 && suspicious * 100 >= total * 35 && ascii * 100 <= total * 65
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SandboxExecutionMode {
    Sandboxed,
    Unsandboxed,
    /// 沙箱不可用且配置允许降级，命令以未沙箱化方式执行；`reason` 为不可用原因。
    DegradedUnsandboxed {
        reason: String,
    },
}

/// 降级执行时写入 stderr 前缀的提示行，让调用方/模型能看到命令未被沙箱保护。
const DEGRADED_SANDBOX_NOTICE: &str =
    "[sandbox unavailable: command ran WITHOUT sandbox protection]";

/// 日志中命令摘要的最大字符数，避免把长命令（可能含敏感内容）整段写入日志。
const COMMAND_SUMMARY_MAX_CHARS: usize = 80;

fn command_summary_for_log(command: &str) -> String {
    let single_line: String = command.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= COMMAND_SUMMARY_MAX_CHARS {
        return single_line;
    }
    let truncated: String = single_line
        .chars()
        .take(COMMAND_SUMMARY_MAX_CHARS)
        .collect();
    format!(
        "{truncated}...[truncated, {} chars total]",
        single_line.chars().count()
    )
}

/// 把“已降级未沙箱执行”的事实写进输出，保证调用方可见。
fn mark_degraded_output(mut output: ShellOutput, reason: &str) -> ShellOutput {
    let notice = format!("{DEGRADED_SANDBOX_NOTICE} reason: {reason}");
    output.stderr = if output.stderr.is_empty() {
        notice
    } else {
        format!("{notice}\n{}", output.stderr)
    };
    output
}

/// 沙箱拒绝提示行：让调用方/模型区分“沙箱挡住了”与“命令自己失败了”。
const SANDBOX_DENIAL_NOTICE: &str = "[sandbox: the command appears to have been blocked by the sandbox policy (not a failure of the command itself); do not retry the same command unchanged. Ask the user to adjust the sandbox settings or approve access if the operation is needed]";

/// 沙箱拒绝时各平台常见的 stderr 特征（小写比较）。
///
/// 只识别“文件系统被拒绝/只读”这类文本，不识别普通的 `command not found` 或应用层错误。
///
/// 注意这是启发式：`operation not permitted` 与 `access is denied` 也可能由非沙箱原因产生
/// （例如没有权限的 chown、被其他进程占用的文件），所以提示文案用 “appears”。
/// 刻意**不**匹配 `sandbox-exec: ` 前缀：它同样出现在 `execvp() ... No such file` 这类
/// 与策略无关的启动失败里。macOS 的 `Sandbox: ... deny(...)` 通常写入系统日志而不是子进程
/// stderr，所以也没有依赖它；macOS 上实际靠 `operation not permitted`（EPERM）识别。
const SANDBOX_DENIAL_MARKERS: &[&str] = &[
    "operation not permitted",
    "read-only file system",
    "access is denied",
];

/// 非零退出且 stderr 含沙箱拒绝特征时返回 true。退出码为 0 或超时一律不判定。
fn looks_like_sandbox_denial(output: &ShellOutput) -> bool {
    if output.timed_out || output.exit_code.is_none_or(|code| code == 0) {
        return false;
    }
    let stderr = output.stderr.to_lowercase();
    SANDBOX_DENIAL_MARKERS
        .iter()
        .any(|marker| stderr.contains(marker))
}

/// 在 stderr 前追加沙箱拒绝提示（只追加一次）。不改变退出码与原始输出。
fn mark_sandbox_denial_output(mut output: ShellOutput) -> ShellOutput {
    if output.stderr.contains(SANDBOX_DENIAL_NOTICE) {
        return output;
    }
    output.stderr = if output.stderr.is_empty() {
        SANDBOX_DENIAL_NOTICE.to_string()
    } else {
        format!(
            "{SANDBOX_DENIAL_NOTICE}
{}",
            output.stderr
        )
    };
    output
}

/// Shell 执行器。
///
/// 执行器持有路径守卫和策略，确保命令在允许目录内并经过权限决策。
/// 支持沙箱隔离执行，保护系统安全。
#[derive(Debug, Clone)]
pub struct ShellExecutor {
    live_settings: Option<Arc<dyn LiveSandboxSettings>>,
    live_revision: Arc<RwLock<Option<u64>>>,
    /// 路径守卫。
    guard: PathGuard,
    /// 权限策略。
    policy: PermissionPolicy,
    /// 沙箱管理器（可选）。
    sandbox_manager: Option<Arc<SandboxManager>>,
    /// 沙箱策略（可选）。
    sandbox_policy: Option<SandboxPolicy>,
    /// 是否启用沙箱。
    sandbox_enabled: bool,
    /// 沙箱执行和降级语义。
    sandbox_options: Option<SandboxExecutionOptions>,
    /// 当前会话经用户确认的工作区外路径。
    approved_paths: Arc<RwLock<Vec<std::path::PathBuf>>>,
    approved_read_paths: Arc<RwLock<Vec<std::path::PathBuf>>>,
}

pub trait LiveSandboxSettings: Send + Sync + std::fmt::Debug {
    fn load(&self) -> Result<SandboxExecutionOptions, String>;
    fn full_access(&self) -> bool {
        false
    }
    fn revision(&self) -> Option<u64> {
        None
    }
}

impl ShellExecutor {
    /// 创建 Shell 执行器。
    ///
    /// `guard` 限制工作目录；`policy` 控制 shell 操作是否允许。
    pub fn new(guard: PathGuard, policy: PermissionPolicy) -> Self {
        Self {
            live_settings: None,
            live_revision: Arc::new(RwLock::new(None)),
            guard,
            policy,
            sandbox_manager: None,
            sandbox_policy: None,
            sandbox_enabled: false,
            sandbox_options: None,
            approved_paths: Arc::new(RwLock::new(Vec::new())),
            approved_read_paths: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// 判断路径是否需要额外的文件权限确认。
    pub fn path_requires_permission(&self, path: impl AsRef<std::path::Path>) -> bool {
        self.refresh_live_authorization();
        let resolved = normalize_path(
            &std::fs::canonicalize(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf()),
        );
        let path = resolved.as_path();
        // Paths that are explicitly forbidden remain blocked and must never be
        // upgraded by a prompt.  For sandboxed execution, however, even paths
        // inside the normal workspace root need an explicit user decision:
        // granting the path is what allows the OS sandbox ACL to be expanded.
        // Previously `guard_resolve(...).is_ok()` short-circuited here, so an
        // AppContainer ACL/GetNamedSecurityInfo failure surfaced as a hard
        // denial without giving the user a chance to approve it.
        if PathGuard::is_forbidden(path)
            && !self
                .live_settings
                .as_ref()
                .is_some_and(|settings| settings.full_access())
        {
            return false;
        }
        if self
            .approved_paths
            .read()
            .map(|paths| paths.iter().any(|root| path.starts_with(root)))
            .unwrap_or(false)
        {
            return false;
        }
        // Sandboxed commands require an explicit filesystem permission request
        // regardless of the legacy PathGuard result.  Unsandboxed execution
        // keeps the historical guard behaviour for compatibility.
        if self
            .live_settings
            .as_ref()
            .map(|settings| {
                settings
                    .load()
                    .map(|options| options.enabled)
                    .unwrap_or(true)
            })
            .unwrap_or(self.sandbox_enabled)
        {
            return true;
        }
        self.guard.guard_resolve(path).is_err()
    }

    /// 记录用户确认的文件系统根目录，仅会话内生效。
    pub fn grant_path(&self, path: impl Into<std::path::PathBuf>) -> Result<(), ShellError> {
        self.grant_path_access(path.into(), true)
    }

    /// Read/execute approval must never become a writable workspace grant.
    pub fn grant_read_path(&self, path: impl Into<std::path::PathBuf>) -> Result<(), ShellError> {
        self.grant_path_access(path.into(), false)
    }

    pub fn path_requires_read_permission(&self, path: impl AsRef<std::path::Path>) -> bool {
        self.refresh_live_authorization();
        let path = normalize_path(
            &std::fs::canonicalize(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf()),
        );
        if self
            .approved_read_paths
            .read()
            .map(|paths| {
                paths
                    .iter()
                    .any(|root| path == *root || (root.is_dir() && path.starts_with(root)))
            })
            .unwrap_or(false)
        {
            return false;
        }
        self.path_requires_permission(path)
    }

    fn grant_path_access(&self, path: std::path::PathBuf, write: bool) -> Result<(), ShellError> {
        self.refresh_live_authorization();
        let path = normalize_path(&path);
        if PathGuard::is_forbidden(&path)
            && !self
                .live_settings
                .as_ref()
                .is_some_and(|settings| settings.full_access())
        {
            return Err(ShellError::Permission(
                poem_permission::PermissionError::OutsideAllowedRoots {
                    path: path.display().to_string(),
                },
            ));
        }
        let resolved = normalize_path(&std::fs::canonicalize(&path).unwrap_or(path));
        if PathGuard::is_forbidden(&resolved)
            && !self
                .live_settings
                .as_ref()
                .is_some_and(|settings| settings.full_access())
        {
            return Err(ShellError::Permission(
                poem_permission::PermissionError::OutsideAllowedRoots {
                    path: resolved.display().to_string(),
                },
            ));
        }
        let mut paths = if write {
            &self.approved_paths
        } else {
            &self.approved_read_paths
        }
        .write()
        .map_err(|_| ShellError::InvalidInput {
            reason: "approved path lock poisoned".to_string(),
        })?;
        if !paths.iter().any(|root| root == &resolved) {
            paths.push(resolved);
        }
        Ok(())
    }

    fn is_path_approved(&self, path: &std::path::Path) -> bool {
        self.approved_paths
            .read()
            .map(|paths| paths.iter().any(|root| path.starts_with(root)))
            .unwrap_or(false)
    }

    /// 返回当前会话已确认的路径根目录快照，供 OS 沙箱策略构造使用。
    pub fn approved_paths(&self) -> Vec<std::path::PathBuf> {
        self.approved_paths
            .read()
            .map(|paths| paths.clone())
            .unwrap_or_default()
    }

    fn policy_with_approved_paths(&self) -> SandboxPolicy {
        let mut policy = self
            .sandbox_policy
            .clone()
            .unwrap_or_else(SandboxPolicy::moderate);
        let write_paths = self.approved_paths();
        let read_paths = self
            .approved_read_paths
            .read()
            .map(|paths| paths.clone())
            .unwrap_or_default();
        for path in read_paths.iter().chain(write_paths.iter()) {
            let path = path.to_string_lossy().into_owned();
            if !policy.filesystem.readable_roots.contains(&path) {
                policy.filesystem.readable_roots.push(path);
            }
        }
        for path in write_paths {
            let path = path.to_string_lossy().into_owned();
            if !policy.filesystem.writable_roots.contains(&path) {
                policy.filesystem.writable_roots.push(path);
            }
            policy.filesystem.level = poem_sandbox::FsAccessLevel::ReadWrite;
        }
        policy
    }

    /// 启用沙箱执行。
    ///
    /// 使用默认的沙箱管理器和中等安全策略。
    pub fn with_sandbox(self) -> Self {
        self.with_sandbox_options(SandboxExecutionOptions::required(SandboxPolicy::moderate()))
    }

    /// 使用自定义沙箱配置。
    ///
    /// `manager` 是沙箱管理器；`policy` 是沙箱策略。
    pub fn with_sandbox_config(
        mut self,
        manager: Arc<SandboxManager>,
        policy: SandboxPolicy,
    ) -> Self {
        self.sandbox_manager = Some(manager);
        self.sandbox_policy = Some(policy.clone());
        self.sandbox_enabled = true;
        self.sandbox_options = Some(SandboxExecutionOptions::required(policy));
        self
    }

    /// 使用已解析的应用配置构建真实沙箱执行器。
    pub fn with_sandbox_options(mut self, options: SandboxExecutionOptions) -> Self {
        self.sandbox_enabled = options.enabled;
        self.sandbox_policy = Some(options.policy.clone());
        self.sandbox_manager = options
            .enabled
            .then(|| Arc::new(SandboxManager::new().with_default_policy(options.policy.clone())));
        self.sandbox_options = Some(options);
        self
    }

    /// 复用会话级沙箱批准路径，使主 Agent 与子 Agent 的 OS 沙箱权限一致。
    pub fn with_shared_approved_paths(
        mut self,
        paths: Arc<RwLock<Vec<std::path::PathBuf>>>,
    ) -> Self {
        self.approved_paths = paths;
        self
    }

    pub fn with_shared_approved_read_paths(
        mut self,
        paths: Arc<RwLock<Vec<std::path::PathBuf>>>,
    ) -> Self {
        self.approved_read_paths = paths;
        self
    }

    /// 设置是否启用沙箱。
    pub fn set_sandbox_enabled(&mut self, enabled: bool) {
        self.live_settings = None;
        self.sandbox_enabled = enabled;
    }

    pub fn with_live_settings(mut self, settings: Arc<dyn LiveSandboxSettings>) -> Self {
        *self
            .live_revision
            .write()
            .unwrap_or_else(|error| error.into_inner()) = settings.revision();
        self.live_settings = Some(settings);
        self
    }

    fn refresh_live_authorization(&self) {
        if let Some(revision) = self
            .live_settings
            .as_ref()
            .and_then(|settings| settings.revision())
        {
            let mut previous = self
                .live_revision
                .write()
                .unwrap_or_else(|error| error.into_inner());
            if *previous != Some(revision) {
                self.approved_paths
                    .write()
                    .unwrap_or_else(|error| error.into_inner())
                    .clear();
                self.approved_read_paths
                    .write()
                    .unwrap_or_else(|error| error.into_inner())
                    .clear();
                *previous = Some(revision);
            }
        }
    }

    /// 获取沙箱是否可用。
    pub fn is_sandbox_available(&self) -> bool {
        self.sandbox_manager.as_ref().is_some_and(|manager| {
            self.sandbox_policy
                .as_ref()
                .is_some_and(|policy| manager.has_backend_for_policy(policy))
        })
    }

    /// 检查命令是否应该在沙箱中执行。
    ///
    /// 如果沙箱已启用且有可用后端，返回 true。
    fn should_use_sandbox(&self) -> bool {
        self.sandbox_enabled && self.is_sandbox_available()
    }

    fn needs_sandbox_runtime_probe(&self, command: &str) -> bool {
        self.sandbox_execution_mode(command)
            .is_ok_and(|mode| matches!(mode, SandboxExecutionMode::Sandboxed))
            && self.sandbox_policy.as_ref().is_none_or(|policy| {
                policy.filesystem.level != poem_sandbox::FsAccessLevel::Full
                    || policy.network.level != poem_sandbox::NetworkAccessLevel::Full
            })
    }

    /// The default language advertised by the generic command tool must match
    /// the interpreter selected by execution, including sandbox compatibility.
    pub fn default_shell_kind(&self) -> Option<ShellKind> {
        let (program, _) = if self.sandbox_enabled {
            ShellKind::System.sandbox_program_and_args("", self.needs_sandbox_runtime_probe(""))?
        } else {
            ShellKind::System.try_program_and_args()?
        };
        Some(effective_shell_kind(ShellKind::System, &program))
    }

    /// 校验 shell 请求并构造可执行命令的公共前置状态。
    ///
    /// `request` 是待执行请求；返回值包含规范化工作目录、程序路径和参数前缀。
    /// 解释器就绪探测只运行无副作用的启动命令，用户命令在校验后才启动。
    fn prepare_command(
        &self,
        request: &ShellRequest,
    ) -> Result<(std::path::PathBuf, std::path::PathBuf, Vec<String>), ShellError> {
        if request.command.trim().is_empty() {
            return Err(ShellError::InvalidInput {
                reason: t("shell.commandCannotBeEmpty"),
            });
        }
        if request.cancelled
            || request
                .cancellation_token
                .as_ref()
                .is_some_and(crate::ShellCancellationToken::is_cancelled)
        {
            return Err(ShellError::Cancelled);
        }

        // Resolve explicit executables before auto-detection. A missing custom
        // executable is an error, never a silent fallback to another shell.
        let override_key = match request.shell {
            ShellKind::Bash => Some("POEM_EXEC_BASH"),
            ShellKind::PowerShell => Some("POEM_EXEC_POWERSHELL"),
            _ => None,
        };
        let configured =
            override_key.and_then(|key| request.env.iter().rev().find(|(name, _)| name == key));
        let (program, args) = if crate::wsl::selected(request) {
            (std::path::PathBuf::from("wsl.exe"), vec![])
        } else if let Some((_, value)) = configured {
            let program = std::path::PathBuf::from(value);
            if !program.is_absolute() || !program.is_file() {
                return Err(ShellError::InvalidInput {
                    reason: format!(
                        "configured shell executable does not exist: {}",
                        program.display()
                    ),
                });
            }
            let args = if request.shell == ShellKind::Bash {
                vec!["-lc"]
            } else {
                vec!["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
            };
            (program, args)
        } else if self.sandbox_enabled {
            request.shell
                .sandbox_program_and_args(&request.command, self.needs_sandbox_runtime_probe(&request.command))
                .ok_or_else(|| ShellError::InvalidInput {
                    reason: format!(
                        "no compatible {} interpreter could initialize inside the sandbox; host execution was not attempted",
                        request.shell.name()
                    ),
                })?
        } else {
            request
                .shell
                .try_program_and_args_for_command(&request.command)
                .ok_or_else(|| ShellError::InvalidInput {
                    reason: request.shell.unavailable_reason(),
                })?
        };
        let effective_shell = effective_shell_kind(request.shell, &program);
        if is_dangerous_command(&request.command, effective_shell) {
            return Err(ShellError::InvalidInput {
                reason: t("shell.commandContainsDangerousPattern"),
            });
        }

        let requested_cwd = normalize_shell_cwd(&request.cwd);
        let cwd = match self.guard.guard_resolve(&requested_cwd) {
            Ok(path) => path.normalized,
            Err(_error)
                if (!PathGuard::is_forbidden(&requested_cwd)
                    || self
                        .live_settings
                        .as_ref()
                        .is_some_and(|settings| settings.full_access()))
                    && self.is_path_approved(&requested_cwd) =>
            {
                normalize_path(&requested_cwd)
            }
            Err(error) => return Err(ShellError::Permission(error)),
        };
        let operation = PermissionOperation::new("shell").map_err(ShellError::Permission)?;
        let allowed = self.policy.rules.iter().any(|rule| {
            rule.effect == PermissionEffect::Allow
                && rule.matches(&operation, Some(&cwd.to_string_lossy().replace('\\', "/")))
        });
        if !allowed || self.policy.default_effect == PermissionEffect::Deny {
            return Err(ShellError::Permission(
                poem_permission::PermissionError::InvalidRule {
                    reason: t("shell.permissionNotAllowed"),
                },
            ));
        }

        if crate::wsl::selected(request) {
            let policy = self
                .sandbox_enabled
                .then(|| self.policy_with_approved_paths());
            let (program, args) =
                crate::wsl::command(request, &cwd, policy.as_ref(), &self.approved_paths())?;
            return Ok((cwd, program, args));
        }
        Ok((cwd, program, args.into_iter().map(str::to_owned).collect()))
    }

    /// 执行 Shell 命令。
    ///
    /// `request` 是执行请求；返回值包含 stdout、stderr 和退出码。
    /// 使用 tokio 异步执行，支持超时和取消。
    /// Windows shell 按 PowerShell → pwsh → CMD → Git Bash 的顺序解析；
    /// 全部不可用时在启动前返回明确错误。
    /// 新增功能：命令注入保护、进程树管理、编码处理、沙箱隔离。
    pub async fn execute(&self, request: ShellRequest) -> Result<ShellOutput, ShellError> {
        self.refresh_live_authorization();
        let selected;
        let executor = if let Some(settings) = &self.live_settings {
            let options = settings
                .load()
                .map_err(|reason| ShellError::SandboxUnavailable { reason })?;
            selected = self.clone().with_sandbox_options(options);
            &selected
        } else {
            self
        };
        executor.enforce_denied_paths(&request)?;
        let _process_permit = acquire_shell_process_permit(&request).await?;
        #[cfg(windows)]
        if crate::wsl::selected(&request) {
            return executor.execute_windows_job_contained(request).await;
        }
        let mode = executor.sandbox_execution_mode(&request.command)?;
        let degraded_reason = match &mode {
            SandboxExecutionMode::DegradedUnsandboxed { reason } => {
                tracing::warn!(
                    reason = %reason,
                    command = %command_summary_for_log(&request.command),
                    "sandbox unavailable; running command WITHOUT sandbox (fail_if_unavailable=false, allow_unsandboxed_commands=true)"
                );
                Some(reason.clone())
            }
            _ => None,
        };
        let output = match mode {
            SandboxExecutionMode::Sandboxed => executor.execute_sandboxed(request).await?,
            SandboxExecutionMode::Unsandboxed
            | SandboxExecutionMode::DegradedUnsandboxed { .. } => {
                #[cfg(windows)]
                {
                    executor.execute_windows_job_contained(request).await?
                }
                #[cfg(not(windows))]
                {
                    executor.execute_unsandboxed(request).await?
                }
            }
        };
        Ok(match degraded_reason {
            Some(reason) => mark_degraded_output(output, &reason),
            None => output,
        })
    }

    /// deny 路径的纵深防御检查。
    ///
    /// Current process backends cannot represent exclusions inside an allowed root.
    /// Reject execution, including excluded/host commands, rather than promising
    /// protection that a script or variable expansion can bypass.
    fn enforce_denied_paths(&self, request: &ShellRequest) -> Result<(), ShellError> {
        let Some(options) = self.sandbox_options.as_ref() else {
            return Ok(());
        };
        if options.denied_read_roots.is_empty() && options.denied_write_roots.is_empty() {
            return Ok(());
        }
        let base = if request.cwd.is_absolute() {
            request.cwd.clone()
        } else {
            std::env::current_dir()
                .map(|directory| directory.join(&request.cwd))
                .unwrap_or_else(|_| request.cwd.clone())
        };
        let normalize = |value: &str| value.replace('\\', "/").to_ascii_lowercase();
        let denied: Vec<String> = options
            .denied_read_roots
            .iter()
            .chain(options.denied_write_roots.iter())
            .map(|root| normalize(root))
            .collect();
        for token in command_path_tokens(&request.command) {
            let candidate = if Path::new(&token).is_absolute() {
                PathBuf::from(&token)
            } else {
                base.join(&token)
            };
            let candidate = normalize(&normalize_lexically(&candidate).to_string_lossy());
            if denied.iter().any(|root| {
                !root.is_empty()
                    && (candidate == *root || candidate.starts_with(&format!("{root}/")))
            }) {
                return Err(ShellError::FilesystemPermission {
                    reason: format!(
                        "command references a path excluded by the sandbox deny policy: {token}"
                    ),
                });
            }
        }
        Err(ShellError::FilesystemPermission {
            reason: "Shell execution is blocked because the selected process sandbox cannot enforce denyRead/denyWrite exclusions. File tools can still operate under the path policy.".into(),
        })
    }

    fn sandbox_execution_mode(&self, command: &str) -> Result<SandboxExecutionMode, ShellError> {
        if !self.sandbox_enabled {
            return Ok(SandboxExecutionMode::Unsandboxed);
        }
        let options = self.sandbox_options.as_ref();
        if options.is_some_and(|options| options.command_is_excluded(command)) {
            if options.is_some_and(|options| options.allow_unsandboxed_commands) {
                return Ok(SandboxExecutionMode::Unsandboxed);
            }
            return Err(ShellError::SandboxUnavailable {
                reason: t("shell.excludedCommandNotAllowHostExecution"),
            });
        }
        if self.should_use_sandbox() {
            return Ok(SandboxExecutionMode::Sandboxed);
        }
        let unavailable_reason = self
            .sandbox_manager
            .as_ref()
            .zip(self.sandbox_policy.as_ref())
            .and_then(|(manager, policy)| manager.policy_preflight(policy).err())
            .map(|error| {
                t_with_params(
                    "shell.sandboxPreflightFailed",
                    &[("error", &error.to_string())],
                )
            })
            .unwrap_or_else(|| t("shell.sandboxEnabledButNoBackend").to_string());
        if options.is_some_and(|options| {
            !options.fail_if_unavailable && options.allow_unsandboxed_commands
        }) {
            return Ok(SandboxExecutionMode::DegradedUnsandboxed {
                reason: unavailable_reason,
            });
        }
        Err(ShellError::SandboxUnavailable {
            reason: unavailable_reason,
        })
    }

    /// 在沙箱中执行 Shell 命令。
    ///
    /// 使用 SandboxManager 提供隔离环境执行命令。
    async fn execute_sandboxed(&self, request: ShellRequest) -> Result<ShellOutput, ShellError> {
        let (cwd, program, args) = self.prepare_command(&request)?;

        let manager = self
            .sandbox_manager
            .as_ref()
            .ok_or_else(|| ShellError::InvalidInput {
                reason: t("shell.sandboxManagerNotConfigured"),
            })?;

        let mut policy = self.policy_with_approved_paths();
        let request_timeout_secs = request.timeout.as_secs().max(1);
        if policy.timeout_secs == 0 || request_timeout_secs < policy.timeout_secs {
            policy.timeout_secs = request_timeout_secs;
        }

        // 构建完整的命令行
        let full_command = program.to_string_lossy().to_string();
        let mut full_args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        // Windows PowerShell's STA wait path can fail inside an AppContainer.
        // Use MTA for sandboxed, noninteractive scripts; host execution retains
        // its configured apartment mode.
        #[cfg(windows)]
        if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
            if let Some(index) = full_args
                .iter()
                .position(|arg| arg.eq_ignore_ascii_case("-Command"))
            {
                full_args.insert(index, "-Mta".into());
            }
        }
        full_args.push(
            if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
                prepare_sandboxed_powershell_command(&request.command, &cwd)
            } else {
                request.command.clone()
            },
        );

        // 设置环境变量
        let mut env = std::collections::HashMap::new();
        for (key, value) in &request.env {
            env.insert(key.clone(), value.clone());
        }

        let started_at = Instant::now();
        let sandbox_cancellation = SandboxCancellationToken::new();
        let cancellation_bridge_done = Arc::new(AtomicBool::new(false));
        if let Some(shell_cancellation) = request.cancellation_token.clone() {
            let sandbox_cancellation_for_thread = sandbox_cancellation.clone();
            let done_for_thread = Arc::clone(&cancellation_bridge_done);
            let _ = std::thread::Builder::new()
                .name("poem-sandbox-cancel-bridge".to_string())
                .spawn(move || {
                    while !shell_cancellation.is_cancelled()
                        && !done_for_thread.load(Ordering::SeqCst)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    if shell_cancellation.is_cancelled() {
                        sandbox_cancellation_for_thread.cancel();
                    }
                });
        }

        // 使用沙箱执行（传入工作目录和环境变量）
        let result = manager
            .execute_with_context_controlled(
                &full_command,
                &full_args,
                env,
                Some(cwd.clone()),
                &policy,
                sandbox_cancellation,
            )
            .await
            .map_err(|error| match error {
                SandboxError::Cancelled => ShellError::Cancelled,
                SandboxError::FsDenied(reason) => ShellError::FilesystemPermission { reason },
                error => ShellError::InvalidInput {
                    reason: t_with_params(
                        "shell.sandboxExecutionFailed",
                        &[("error", &error.to_string())],
                    ),
                },
            });
        cancellation_bridge_done.store(true, Ordering::SeqCst);
        let result = result?;

        let duration_ms = started_at.elapsed().as_millis() as u64;

        // 处理沙箱执行结果
        if result.timed_out {
            return Ok(timeout_output(
                request.timeout,
                result.stdout,
                result.stderr,
                duration_ms,
            ));
        }

        let output = ShellOutput {
            exit_code: Some(result.exit_code),
            stdout: result.stdout,
            stderr: result.stderr,
            timed_out: false,
            duration_ms,
        };
        Ok(if looks_like_sandbox_denial(&output) {
            tracing::info!(target: "poem_shell::sandbox", exit_code = ?output.exit_code, "command output looks like a sandbox denial");
            mark_sandbox_denial_output(output)
        } else {
            output
        })
    }

    #[cfg(windows)]
    async fn execute_windows_job_contained(
        &self,
        request: ShellRequest,
    ) -> Result<ShellOutput, ShellError> {
        let (cwd, program, args) = self.prepare_command(&request)?;
        let mut policy = SandboxPolicy::relaxed();
        policy.network.level = NetworkAccessLevel::Full;
        let request_timeout_secs = request.timeout.as_secs().max(1);
        if policy.timeout_secs == 0 || request_timeout_secs < policy.timeout_secs {
            policy.timeout_secs = request_timeout_secs;
        }

        let full_command = program.to_string_lossy().to_string();
        let mut full_args: Vec<String> = args.iter().map(|value| value.to_string()).collect();
        full_args.push(
            if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
                prepare_powershell_command(&request.command)
            } else {
                request.command.clone()
            },
        );
        let env = request.env.iter().cloned().collect();
        let sandbox_cancellation = SandboxCancellationToken::new();
        let cancellation_bridge_done = Arc::new(AtomicBool::new(false));
        if let Some(shell_cancellation) = request.cancellation_token.clone() {
            let sandbox_cancellation_for_thread = sandbox_cancellation.clone();
            let done_for_thread = Arc::clone(&cancellation_bridge_done);
            let _ = std::thread::Builder::new()
                .name("poem-job-cancel-bridge".to_string())
                .spawn(move || {
                    while !shell_cancellation.is_cancelled()
                        && !done_for_thread.load(Ordering::SeqCst)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    if shell_cancellation.is_cancelled() {
                        sandbox_cancellation_for_thread.cancel();
                    }
                });
        }
        let started_at = Instant::now();
        let result = SandboxManager::new()
            .execute_with_context_controlled(
                &full_command,
                &full_args,
                env,
                Some(cwd),
                &policy,
                sandbox_cancellation,
            )
            .await
            .map_err(|error| match error {
                SandboxError::Cancelled => ShellError::Cancelled,
                SandboxError::FsDenied(reason) => ShellError::FilesystemPermission { reason },
                error => ShellError::InvalidInput {
                    reason: t_with_params(
                        "shell.windowsJobObjectFailed",
                        &[("error", &error.to_string())],
                    ),
                },
            });
        cancellation_bridge_done.store(true, Ordering::SeqCst);
        let result = result?;
        let duration_ms = started_at.elapsed().as_millis() as u64;

        if result.timed_out {
            return Ok(timeout_output(
                request.timeout,
                result.stdout,
                result.stderr,
                duration_ms,
            ));
        }

        Ok(ShellOutput {
            exit_code: Some(result.exit_code),
            stdout: result.stdout,
            stderr: result.stderr,
            timed_out: false,
            duration_ms,
        })
    }

    /// 不使用沙箱直接执行 Shell 命令。
    ///
    /// 原始执行逻辑，用于沙箱未启用或不可用的情况。
    #[cfg_attr(windows, allow(dead_code))]
    async fn execute_unsandboxed(&self, request: ShellRequest) -> Result<ShellOutput, ShellError> {
        let (cwd, program, args) = self.prepare_command(&request)?;
        let mut cmd = Command::new(&program);
        let command = if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
            prepare_powershell_command(&request.command)
        } else {
            request.command.clone()
        };
        cmd.args(&args)
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null());

        if request.capture_output {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        } else {
            cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }

        // 设置环境变量
        for (key, value) in &request.env {
            cmd.env(key, value);
        }
        configure_process_tree(&mut cmd);

        let started_at = Instant::now();
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ShellError::Io {
                    context: format!(
                        "{} ({})",
                        t("shell.startShellFailed"),
                        request.shell.unavailable_reason()
                    ),
                    source: error,
                });
            }
            Err(error) => {
                return Err(ShellError::Io {
                    context: t("shell.startShellFailed"),
                    source: error,
                });
            }
        };

        let child_pid = spawned_child_pid(&child)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdout_reader = tokio::spawn(async move {
            let mut output = Vec::new();
            if let Some(mut stream) = stdout {
                stream.read_to_end(&mut output).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(output)
        });
        let stderr_reader = tokio::spawn(async move {
            let mut output = Vec::new();
            if let Some(mut stream) = stderr {
                stream.read_to_end(&mut output).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(output)
        });

        // 使用 tokio::time::timeout 实现异步超时
        let timeout_future = tokio::time::sleep(request.timeout);
        let cancellation_token = request.cancellation_token.clone();
        let cancellation_future = async move {
            loop {
                if cancellation_token
                    .as_ref()
                    .is_some_and(crate::ShellCancellationToken::is_cancelled)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let wait_future = child.wait();

        tokio::select! {
            result = wait_future => {
                let status = result.map_err(|error| ShellError::Io {
                    context: t("shell.waitShellExitFailed"),
                    source: error,
                })?;
                let duration_ms = started_at.elapsed().as_millis() as u64;
                let stdout = read_joined_output_with_grace(stdout_reader).await;
                let stderr = read_joined_output_with_grace(stderr_reader).await;
                let stdout = decode_shell_output(effective_shell_kind(request.shell, &program), &stdout);
                let stderr = decode_shell_output(effective_shell_kind(request.shell, &program), &stderr);

                Ok(ShellOutput {
                    exit_code: status.code(),
                    stdout,
                    stderr,
                    timed_out: false,
                    duration_ms,
                })
            }
            _ = timeout_future => {
                // 超时时终止进程树
                kill_process_tree(child_pid, request.shell).await;
                let _ = child.wait().await;
                let stdout = read_joined_output_with_grace(stdout_reader).await;
                let stderr = read_joined_output_with_grace(stderr_reader).await;
                let stdout = decode_shell_output(effective_shell_kind(request.shell, &program), &stdout);
                let stderr = decode_shell_output(effective_shell_kind(request.shell, &program), &stderr);
                Ok(timeout_output(
                    request.timeout,
                    stdout,
                    stderr,
                    started_at.elapsed().as_millis() as u64,
                ))
            }
            _ = cancellation_future => {
                stdout_reader.abort();
                stderr_reader.abort();
                kill_process_tree(child_pid, request.shell).await;
                let _ = child.wait().await;
                Err(ShellError::Cancelled)
            }
        }
    }

    /// 执行 Shell 命令并把 stdout/stderr 直接写入指定文件。
    ///
    /// `request` 是 shell 请求；`output_path` 是后台任务 output 文件路径。
    /// 该路径会以 append/create 方式打开，stdout 和 stderr 都写入同一文件，复刻旧版
    /// file-mode `TaskOutput` 让模型可以在任务运行中读取部分输出的行为。
    pub async fn execute_to_file(
        &self,
        request: ShellRequest,
        output_path: impl AsRef<Path>,
    ) -> Result<ShellOutput, ShellError> {
        self.execute_to_file_with_pid_callback(request, output_path, None)
            .await
    }

    /// 执行 Shell 命令并把 stdout/stderr 直接写入指定文件，同时暴露子进程 PID。
    ///
    /// `on_pid` 在进程成功启动后立即调用，调用失败不会影响命令执行。
    pub async fn execute_to_file_with_pid_callback(
        &self,
        request: ShellRequest,
        output_path: impl AsRef<Path>,
        on_pid: Option<std::sync::Arc<dyn Fn(u32) + Send + Sync>>,
    ) -> Result<ShellOutput, ShellError> {
        self.refresh_live_authorization();
        let current;
        let executor = if let Some(settings) = &self.live_settings {
            let options = settings
                .load()
                .map_err(|reason| ShellError::SandboxUnavailable { reason })?;
            current = self.clone().with_sandbox_options(options);
            &current
        } else {
            self
        };
        executor.enforce_denied_paths(&request)?;
        // Background execution must enforce the same sandbox policy as foreground
        // execution. Sandboxed backends capture output; publish it on completion.
        if executor.sandbox_enabled {
            let output = executor.execute(request).await?;
            let path = output_path.as_ref();
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|source| ShellError::Io {
                    context: t("shell.createOutputDirFailed"),
                    source,
                })?;
            }
            std::fs::write(path, format!("{}{}", output.stdout, output.stderr)).map_err(
                |source| ShellError::Io {
                    context: t("shell.openStdoutFileFailed"),
                    source,
                },
            )?;
            return Ok(output);
        }
        let self_executor = executor;
        let _process_permit = acquire_shell_process_permit(&request).await?;
        let (cwd, program, args) = self_executor.prepare_command(&request)?;
        let output_path = output_path.as_ref();
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| ShellError::Io {
                context: t("shell.createOutputDirFailed"),
                source: error,
            })?;
        }
        let stdout_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(output_path)
            .map_err(|error| ShellError::Io {
                context: t("shell.openStdoutFileFailed"),
                source: error,
            })?;
        let stderr_file = stdout_file.try_clone().map_err(|error| ShellError::Io {
            context: t("shell.openStderrFileFailed"),
            source: error,
        })?;

        let mut cmd = Command::new(&program);
        let command = if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
            prepare_powershell_command(&request.command)
        } else {
            request.command.clone()
        };
        cmd.args(&args)
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));

        for (key, value) in &request.env {
            cmd.env(key, value);
        }
        configure_process_tree(&mut cmd);

        let started_at = Instant::now();
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ShellError::Io {
                    context: format!(
                        "{} ({})",
                        t("shell.startShellFailed"),
                        request.shell.unavailable_reason()
                    ),
                    source: error,
                });
            }
            Err(error) => {
                return Err(ShellError::Io {
                    context: t("shell.startShellFailed"),
                    source: error,
                });
            }
        };
        let child_pid = spawned_child_pid(&child)?;
        if let Some(on_pid) = on_pid {
            on_pid(child_pid);
        }

        let timeout_future = tokio::time::sleep(request.timeout);
        let cancellation_token = request.cancellation_token.clone();
        let cancellation_future = async move {
            loop {
                if cancellation_token
                    .as_ref()
                    .is_some_and(crate::ShellCancellationToken::is_cancelled)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let wait_future = child.wait();

        tokio::select! {
            result = wait_future => {
                let status = result.map_err(|error| ShellError::Io {
                    context: t("shell.waitShellExitFailed"),
                    source: error,
                })?;
                if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
                    normalize_powershell_output_file(output_path).map_err(|error| ShellError::Io {
                        context: t("shell.readOutputFailed"),
                        source: error,
                    })?;
                }
                Ok(ShellOutput {
                    exit_code: status.code(),
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: false,
                    duration_ms: started_at.elapsed().as_millis() as u64,
                })
            }
            _ = timeout_future => {
                kill_process_tree(child_pid, request.shell).await;
                let _ = child.wait().await;
                if effective_shell_kind(request.shell, &program) == ShellKind::PowerShell {
                    let _ = normalize_powershell_output_file(output_path);
                }
                let output = timeout_output(
                    request.timeout,
                    String::new(),
                    String::new(),
                    started_at.elapsed().as_millis() as u64,
                );
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(output_path)
                    .and_then(|mut file| {
                        use std::io::Write as _;
                        writeln!(file, "{}", output.stderr)
                    });
                Ok(output)
            }
            _ = cancellation_future => {
                kill_process_tree(child_pid, request.shell).await;
                let _ = child.wait().await;
                Err(ShellError::Cancelled)
            }
        }
    }
}

/// 读取异步管道任务返回的字节。
///
/// `reader` 是 stdout/stderr 读取任务；JoinError 或 IO 错误都归类为 Shell IO 错误。
#[cfg_attr(windows, allow(dead_code))]
async fn read_joined_output(
    reader: tokio::task::JoinHandle<Result<Vec<u8>, std::io::Error>>,
) -> Result<Vec<u8>, ShellError> {
    reader
        .await
        .map_err(|error| ShellError::Io {
            context: t("shell.readOutputTaskFailed"),
            source: std::io::Error::other(error.to_string()),
        })?
        .map_err(|error| ShellError::Io {
            context: t("shell.readOutputFailed"),
            source: error,
        })
}

/// 子进程退出后等待输出读取任务完成，带宽限期。
///
/// 若命令留下了后台孙进程（例如 `sleep 999 &`）继续持有 stdout/stderr 管道，
/// `read_joined_output` 会永久阻塞，导致工具调用永不返回。这里给一个短暂的
/// 宽限期，超时后放弃剩余输出，保证工具调用一定能结束。
async fn read_joined_output_with_grace(
    reader: tokio::task::JoinHandle<Result<Vec<u8>, std::io::Error>>,
) -> Vec<u8> {
    const GRACE: Duration = Duration::from_secs(2);
    match tokio::time::timeout(GRACE, read_joined_output(reader)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) | Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod dangerous_powershell_removal_tests {
    use super::{ShellKind, is_dangerous_command};

    fn dangerous(command: &str) -> bool {
        is_dangerous_command(command, ShellKind::PowerShell)
            && is_dangerous_command(command, ShellKind::Cmd)
    }

    /// 旧实现只认 `c:`；`D:\` 这类其他盘符的根目录完全没被拦。
    #[test]
    fn recursive_deletion_of_any_drive_root_is_blocked() {
        for command in [
            r"Remove-Item -Recurse -Force D:\",
            r"Remove-Item -Recurse -Force d:/",
            r"Remove-Item -Recurse -Force E:\*",
            r"Remove-Item -Recurse -Force E:",
            r"Remove-Item D:\ -Recurse -Force",
            r"Remove-Item -Path 'D:\' -Recurse",
            r#"Remove-Item -Path "D:\" -Recurse -Force"#,
            r"Remove-Item -Recurse -Force D:\Windows\*",
            r"Remove-Item -Recurse -Force C:\Users\alice\*",
            r"Remove-Item -Recurse -Force $env:WINDIR\*",
            r"rm -r -fo F:\",
            r"Remove-Item -Recurse -Force ~",
            r"Remove-Item -Recurse -Force ~\",
            // 既有行为保持
            r"Remove-Item -Recurse -Force C:\",
            r"Remove-Item -Recurse -Force C:\Windows",
            r"Remove-Item C:\ -Recurse -Force",
            r"rm -r -fo C:\Windows",
            r"Remove-Item -Path 'C:\' -Recurse",
            r"Remove-Item -Recurse -Force $env:USERPROFILE",
            r"Remove-Item -Recurse -Force $HOME",
        ] {
            assert!(dangerous(command), "`{command}` must be blocked");
        }
    }

    /// 旧实现对目标做子串匹配：`c:\` 出现在**任何** C 盘路径里，用户在 C 盘的项目里清理自己的
    /// 构建目录也会被拒绝。这是生产路径上的误拦。
    #[test]
    fn cleaning_a_build_directory_on_the_c_drive_is_not_blocked() {
        for command in [
            r"Remove-Item -Recurse -Force C:\Users\me\project\build",
            r"Remove-Item -Recurse -Force C:\work\repo\target",
            r"Remove-Item -Recurse -Force 'C:\Users\me\My Project\dist'",
            r"Remove-Item -Recurse -Force C:\temp\x",
            r"Remove-Item -Recurse -Force D:\work\build",
            r"Remove-Item -Recurse -Force .\build",
            r"Remove-Item -Recurse -Force build",
            r"Remove-Item -Recurse -Force $env:TEMP\x",
            r"Remove-Item file.txt",
            r"Remove-Item -Force file.txt",
            r"Remove-Item -Recurse .\node_modules",
            r"rm -r -fo .\dist",
            r"Get-ChildItem | Remove-Item -Recurse -Force",
        ] {
            assert!(
                !dangerous(command),
                "`{command}` is ordinary cleanup and must not be blocked"
            );
        }
    }

    #[test]
    fn non_removal_commands_are_never_treated_as_removals() {
        for command in [
            r"Get-ChildItem C:\",
            r"Get-ChildItem -Recurse -Force D:\",
            r"Copy-Item -Recurse -Force C:\a D:\",
            r"dir C:\ -Recurse",
            r"cd C:\",
        ] {
            assert!(!dangerous(command), "`{command}` is not a removal");
        }
    }
}

#[cfg(test)]
mod dangerous_bash_command_tests {
    use super::{ShellKind, is_dangerous_command};

    /// 测试必须走**真实入口** `is_dangerous_command`：它会先把整条命令小写化，直接调内部函数
    /// 会漏掉"大小写在入口被改掉"这一类问题（`$HOME` 变成 `$home`）。
    fn dangerous(command: &str) -> bool {
        is_dangerous_command(command, ShellKind::Bash)
            && is_dangerous_command(command, ShellKind::System)
    }

    /// 修复前这些都**没有**被拦：`rm -Rf /` 只因为没认大写 `R`，`//` 与 `/./` 只因为只比较字面 `/`，
    /// `rm -rf ~` 与 `$HOME` 完全没有规则，`chown -R /` 与 `find / -delete` 没有对应分支。
    #[test]
    fn destructive_commands_that_previously_slipped_through_are_blocked() {
        for command in [
            "rm -Rf /",
            "rm -fR /",
            "rm -R /",
            "rm -rf //",
            "rm -rf ///",
            "rm -rf /./",
            "rm -rf /../",
            "rm -rf /*/",
            "rm -rf ~",
            "rm -rf ~/",
            "rm -rf $HOME",
            "rm -rf ${HOME}",
            "rm -rf $HOME/",
            "rm -rf $'/'",
            r"rm -rf $''/",
            r"rm -rf $'\x2f'",
            r"rm -rf $'\057'",
            r"rm -rf $'\u002f'",
            r"rm -rf $'\U0000002F'",
            "chmod -R 777 /",
            "chmod 777 -R /",
            "chmod -R 777 //",
            "chown -R nobody /",
            "chown -R nobody:nobody /",
            "chgrp -R nobody /",
            "find / -delete",
            "find / -name '*.log' -delete",
            "sudo rm -Rf /",
            "env rm -rf //",
            r"r$''m -rf /",
        ] {
            assert!(dangerous(command), "`{command}` must be blocked");
        }
    }

    /// 既有的拦截不能退化。
    #[test]
    fn previously_blocked_commands_stay_blocked() {
        for command in [
            "rm -rf /",
            "rm -rf /*",
            "rm -rf / --no-preserve-root",
            "rm -rf '/'",
            "rm -rf \"/\"",
            "rm -fr /",
            "rm --recursive --force /",
            "rm -r -f /",
            "rm -rf -- /",
            "/bin/rm -rf /",
            "sudo rm -rf /",
            "env rm -rf /",
            "dd if=/dev/zero of=/dev/sda",
            "dd of=/dev/sda if=/dev/zero",
            "> /dev/sda",
            "cat x > /dev/sda",
            "mv /* /tmp",
            "mkfs.ext4 /dev/sda1",
            "shutdown now",
            ":(){:|:&};:",
        ] {
            assert!(dangerous(command), "`{command}` must stay blocked");
        }
    }

    /// 这是**生产执行路径**：误拦会直接让用户的正常工作失败。所以这些常见、合理的清理命令必须放行。
    #[test]
    fn ordinary_cleanup_and_project_commands_are_not_newly_blocked() {
        for command in [
            "rm -rf target",
            "rm -rf ./target",
            "rm -rf node_modules",
            "rm -rf build dist",
            "rm -rf ~/project/build",
            "rm -rf ~/.cache/foo",
            "rm -rf $HOME/.cache/foo",
            "rm -rf /tmp/mydir",
            "rm -rf /home/user/old",
            "rm -rf /var/tmp/x",
            "rm -rf .",
            "rm -rf *",
            r"rm -rf $'target'",
            r"echo $'hello\nworld'",
            "rm -rf ../old",
            "rm -f file.txt",
            "rm file.txt",
            "rm -r dir",
            "rm -R dir",
            "chmod -R 755 ./dist",
            "chmod 777 file",
            "chmod -R 777 ./tmp",
            "chown -R me ./data",
            "chown me file",
            "find . -delete",
            "find . -name '*.tmp' -delete",
            "find ./target -type f -delete",
            "find /tmp/x -delete",
            "find / -name foo",
            "find / -name foo -print",
            "ls /",
            "ls -R /",
            "cat /etc/hostname",
            "grep -r foo /var/log",
            "du -sh /",
            "mv a b",
            "mv src/* dest/",
        ] {
            assert!(
                !dangerous(command),
                "`{command}` is ordinary work and must not be blocked"
            );
        }
    }

    /// 只拦"根本身"，不拦具体目录：`rm -rf /etc` 是否合理取决于上下文（容器里清理、chroot），
    /// 硬拒绝不能替用户做这个判断；而 `/` 本身没有合法的递归删除场景。
    #[test]
    fn only_the_filesystem_root_itself_is_rejected_not_specific_directories() {
        assert!(dangerous("rm -rf /"));
        assert!(!dangerous("rm -rf /etc"));
        assert!(!dangerous("rm -rf /usr/local/old"));
        assert!(!dangerous("rm -rf /home"));
    }

    /// 管道、分号、`&&` 之后的命令也要被检查（既有的分段逻辑），新规则不能因此失效。
    #[test]
    fn new_rules_apply_inside_compound_commands_and_wrappers() {
        assert!(dangerous("ls && rm -Rf /"));
        assert!(dangerous("echo done; rm -rf ~"));
        assert!(dangerous("cd /tmp && find / -delete"));
        assert!(dangerous("nohup rm -rf // &"));
        assert!(!dangerous("cd /tmp && rm -rf build"));
    }
}

#[cfg(test)]
mod sandbox_denial_detection_tests {
    use super::*;

    fn output(exit: Option<i32>, stderr: &str, timed_out: bool) -> ShellOutput {
        ShellOutput {
            exit_code: exit,
            stdout: String::new(),
            stderr: stderr.to_string(),
            timed_out,
            duration_ms: 1,
        }
    }

    #[test]
    fn recognises_filesystem_denials_from_each_platform() {
        for stderr in [
            "touch: cannot touch '.git/hooks/x': Operation not permitted",
            "bash: .poem/settings.json: Read-only file system",
            "Access is denied.",
        ] {
            assert!(
                looks_like_sandbox_denial(&output(Some(1), stderr, false)),
                "{stderr}"
            );
        }
    }

    #[test]
    fn ordinary_failures_success_and_timeouts_are_not_denials() {
        assert!(!looks_like_sandbox_denial(&output(
            Some(127),
            "bash: foo: command not found",
            false
        )));
        assert!(!looks_like_sandbox_denial(&output(
            Some(2),
            "error: pathspec 'x' did not match",
            false
        )));
        // sandbox-exec 自己的启动失败与沙箱策略无关，不能被当成策略拒绝。
        assert!(!looks_like_sandbox_denial(&output(
            Some(71),
            "sandbox-exec: execvp() of 'foo' failed: No such file or directory",
            false
        )));
        // 退出码 0：即使 stderr 里有相关文字（例如被忽略的警告）也不判定。
        assert!(!looks_like_sandbox_denial(&output(
            Some(0),
            "Operation not permitted (ignored)",
            false
        )));
        assert!(!looks_like_sandbox_denial(&output(
            None,
            "Operation not permitted",
            false
        )));
        assert!(!looks_like_sandbox_denial(&output(
            Some(1),
            "Operation not permitted",
            true
        )));
    }

    #[test]
    fn marking_prepends_notice_once_and_keeps_original_output() {
        let marked =
            mark_sandbox_denial_output(output(Some(1), "touch: Operation not permitted", false));
        assert_eq!(marked.exit_code, Some(1));
        assert!(marked.stderr.starts_with(SANDBOX_DENIAL_NOTICE));
        assert!(marked.stderr.ends_with("touch: Operation not permitted"));
        let twice = mark_sandbox_denial_output(marked.clone());
        assert_eq!(
            twice.stderr, marked.stderr,
            "notice must not be added twice"
        );
        let empty = mark_sandbox_denial_output(output(Some(1), "", false));
        assert_eq!(empty.stderr, SANDBOX_DENIAL_NOTICE);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn audit_read_approvals_never_become_writable_roots() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("python.exe");
        std::fs::write(&program, "fixture").unwrap();
        let executor = super::ShellExecutor::new(
            poem_permission::PathGuard::new([root.path().to_path_buf()]).unwrap(),
            allow_policy(),
        );
        executor.grant_read_path(&program).unwrap();
        let policy = executor.policy_with_approved_paths();
        let program =
            poem_permission::path_guard::normalize_path(&std::fs::canonicalize(program).unwrap())
                .to_string_lossy()
                .into_owned();
        assert!(policy.filesystem.readable_roots.contains(&program));
        assert!(!policy.filesystem.writable_roots.contains(&program));
        assert!(
            !policy
                .protected_write_paths()
                .iter()
                .any(|path| path.starts_with(&program))
        );
        executor.grant_path(&program).unwrap();
        assert!(
            !executor
                .policy_with_approved_paths()
                .protected_write_paths()
                .iter()
                .any(|path| path.starts_with(&program))
        );
    }
    use super::{
        DEGRADED_SANDBOX_NOTICE, ShellExecutor, blocking_kill_process_tree,
        command_summary_for_log, decode_power_shell_output, decode_process_output,
        decode_shell_output, format_duration_like_ts, is_dangerous_command, mark_degraded_output,
        prepare_powershell_command, repair_utf16le_mojibake, timeout_output,
    };
    use crate::{
        SandboxExecutionOptions, ShellCancellationToken, ShellKind, ShellOutput, ShellRequest,
    };
    use encoding_rs::GBK;
    use poem_permission::{
        PathGuard, PermissionEffect, PermissionPolicy, PermissionRule, RuleTarget,
    };
    use poem_sandbox::{NetworkAccessLevel, SandboxPolicy};
    use std::sync::{Mutex, OnceLock};

    #[test]
    fn deny_paths_block_indirect_script_access_even_for_host_execution() {
        let root = std::env::temp_dir();
        let mut options = SandboxExecutionOptions::disabled(&root);
        options.denied_read_roots = vec![root.join("secrets").display().to_string()];
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_options(options);
        for command in ["cd secrets && cat .env", "bash script.sh", "echo harmless"] {
            let request = ShellRequest {
                shell: ShellKind::Bash,
                command: command.into(),
                cwd: root.clone(),
                env: Vec::new(),
                timeout: std::time::Duration::from_secs(1),
                cancelled: false,
                cancellation_token: None,
                capture_output: true,
            };
            assert!(matches!(
                executor.enforce_denied_paths(&request),
                Err(crate::ShellError::FilesystemPermission { .. })
            ));
        }
    }

    #[tokio::test]
    async fn live_sandbox_settings_change_before_the_next_execution() {
        #[derive(Debug)]
        struct Settings(std::sync::RwLock<SandboxExecutionOptions>);
        impl super::LiveSandboxSettings for Settings {
            fn load(&self) -> Result<SandboxExecutionOptions, String> {
                Ok(self.0.read().unwrap().clone())
            }
            fn revision(&self) -> Option<u64> {
                Some(self.0.read().unwrap().enabled as u64)
            }
        }
        let root = std::env::temp_dir();
        let settings = std::sync::Arc::new(Settings(std::sync::RwLock::new(
            SandboxExecutionOptions::disabled(&root),
        )));
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_live_settings(settings.clone());
        let request = || ShellRequest {
            shell: ShellKind::System,
            command: "echo live-policy".into(),
            cwd: root.clone(),
            env: Vec::new(),
            timeout: std::time::Duration::from_secs(5),
            cancelled: false,
            cancellation_token: None,
            capture_output: true,
        };
        assert!(
            executor
                .execute(request())
                .await
                .unwrap()
                .stdout
                .contains("live-policy")
        );
        executor
            .grant_path(root.join("live-authorized-path"))
            .unwrap();
        assert_eq!(executor.approved_paths().len(), 1);
        let mut required = SandboxExecutionOptions::required(SandboxPolicy::moderate());
        required.excluded_commands = vec!["echo*".into()];
        *settings.0.write().unwrap() = required;
        assert!(executor.path_requires_permission(&root));
        assert!(executor.approved_paths().is_empty());
        assert!(matches!(
            executor.execute(request()).await,
            Err(crate::ShellError::SandboxUnavailable { .. })
        ));
        let output_file = root.join("background-policy-output.txt");
        assert!(matches!(
            executor.execute_to_file(request(), &output_file).await,
            Err(crate::ShellError::SandboxUnavailable { .. })
        ));
        assert!(!output_file.exists());
        *settings.0.write().unwrap() = SandboxExecutionOptions::disabled(&root);
        assert!(
            executor
                .execute(request())
                .await
                .unwrap()
                .stdout
                .contains("live-policy")
        );
    }
    use std::time::Duration;

    static PROCESS_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn process_test_lock() -> std::sync::MutexGuard<'static, ()> {
        PROCESS_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 创建允许 shell 的策略。
    fn allow_policy() -> PermissionPolicy {
        PermissionPolicy::new(PermissionEffect::Ask).with_rule(
            PermissionRule::new(
                "shell",
                RuleTarget::Any,
                PermissionEffect::Allow,
                "测试允许",
            )
            .unwrap(),
        )
    }

    #[test]
    fn shell_cwd_strips_powershell_provider_prefix() {
        use super::normalize_shell_cwd;
        assert_eq!(
            normalize_shell_cwd(std::path::Path::new(
                r"Microsoft.PowerShell.Core\FileSystem::C:\poem\repo"
            )),
            std::path::PathBuf::from(r"C:\poem\repo")
        );
        assert_eq!(
            normalize_shell_cwd(std::path::Path::new(
                "microsoft.powershell.core/filesystem::C:/poem/repo"
            )),
            std::path::PathBuf::from("C:/poem/repo")
        );
        assert_eq!(
            normalize_shell_cwd(std::path::Path::new(r"FileSystem::D:\work")),
            std::path::PathBuf::from(r"D:\work")
        );
    }

    #[test]
    fn shell_cwd_strips_verbatim_prefixes() {
        use super::normalize_shell_cwd;
        assert_eq!(
            normalize_shell_cwd(std::path::Path::new(r"\\?\C:\poem\repo")),
            std::path::PathBuf::from(r"C:\poem\repo")
        );
        assert_eq!(
            normalize_shell_cwd(std::path::Path::new(r"\\?\UNC\server\share\dir")),
            std::path::PathBuf::from(r"\\server\share\dir")
        );
    }

    #[test]
    fn shell_cwd_keeps_plain_paths_unchanged() {
        use super::normalize_shell_cwd;
        for plain in [r"C:\poem\repo", "/home/user/project", r"\\server\share"] {
            assert_eq!(
                normalize_shell_cwd(std::path::Path::new(plain)),
                std::path::PathBuf::from(plain)
            );
        }
    }

    #[test]
    fn process_output_decoder_keeps_utf8_and_repairs_gbk() {
        // 合法 UTF-8 不能被误判为 GBK。
        assert_eq!(
            decode_process_output("拒绝访问 ok".as_bytes()),
            "拒绝访问 ok"
        );
        // GBK 字节（中文 Windows 命令行默认输出）在 Windows 上应还原为汉字。
        let (gbk, _, had_errors) = GBK.encode("拒绝访问");
        assert!(!had_errors);
        #[cfg(windows)]
        assert_eq!(decode_process_output(&gbk), "拒绝访问");
        #[cfg(not(windows))]
        let _ = gbk;
    }

    #[test]
    fn powershell_wrapper_turns_errors_into_nonzero_exit() {
        let prepared = prepare_powershell_command("Get-Item C:\\missing");
        assert!(prepared.contains("$ErrorActionPreference = 'Stop'"));
        assert!(prepared.contains("if (-not $?) { exit 1 }"));
        assert!(prepared.contains("exit $LASTEXITCODE"));
        assert!(prepared.contains("catch { [Console]::Error.WriteLine"));
        // The user command must sit on its own line so a trailing line comment
        // cannot swallow the exit logic.
        assert!(prepared.contains("& {\nGet-Item C:\\missing\n} | Out-Default;"));
    }

    #[test]
    fn cmd_output_decodes_gbk_error_text() {
        let (bytes, _, had_errors) = GBK.encode("系统找不到指定的文件");
        assert!(!had_errors);
        assert_eq!(
            decode_shell_output(ShellKind::Cmd, bytes.as_ref()),
            "系统找不到指定的文件"
        );
    }

    #[test]
    fn cmd_output_keeps_valid_utf8() {
        let text = "中文 utf-8 output";
        assert_eq!(decode_shell_output(ShellKind::Cmd, text.as_bytes()), text);
    }

    /// 校验超时输出对齐旧版 ShellCommand。
    #[test]
    fn timeout_output_matches_legacy_exec_result_shape() {
        let output = timeout_output(
            Duration::from_millis(120_000),
            String::new(),
            String::new(),
            120_001,
        );

        assert_eq!(output.exit_code, Some(143));
        assert_eq!(output.stderr, "Command timed out after 2m 0s");
        assert!(output.stdout.is_empty());
        assert!(output.timed_out);
        assert_eq!(output.duration_ms, 120_001);
    }

    #[test]
    fn powershell_decode_keeps_utf8_output() {
        for text in [
            "Mode Length LastWriteTime Name\n源码\n",
            "界界界界",
            "世界🌏",
        ] {
            assert_eq!(decode_power_shell_output(text.as_bytes()), text);
        }
    }

    #[test]
    fn powershell_output_file_preserves_valid_utf8_cjk() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("output.txt");
        let text = "界界界界\n";
        std::fs::write(&path, text).unwrap();
        super::normalize_powershell_output_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn powershell_decode_repairs_utf8_bytes_read_as_utf16le() {
        let mojibake = utf8_bytes_read_as_utf16le_for_test("Mode Length Name");
        let repaired = repair_utf16le_mojibake(&mojibake);
        assert!(repaired.contains("Mode"));
        assert!(repaired.contains("Length"));
        assert!(repaired.contains("Name"));
    }

    #[test]
    fn powershell_decode_handles_gbk_error_output() {
        let (bytes, _, had_errors) = GBK.encode("位置：第 1 行\n表达式错误");
        assert!(!had_errors);
        assert_eq!(
            decode_power_shell_output(bytes.as_ref()),
            "位置：第 1 行\n表达式错误"
        );
    }

    #[test]
    fn powershell_command_uses_powershell_escaping_for_nested_commands() {
        let command = "powershell.exe -Command \"Write-Output \\\"中文\\\"\"";
        let prepared = prepare_powershell_command(command);
        assert!(prepared.contains("`\"中文`\""));
        assert!(prepared.contains("[Console]::OutputEncoding"));
    }

    fn utf8_bytes_read_as_utf16le_for_test(text: &str) -> String {
        text.as_bytes()
            .chunks(2)
            .map(|chunk| {
                let lo = chunk[0];
                let hi = chunk.get(1).copied().unwrap_or(0);
                char::from_u32(u16::from_le_bytes([lo, hi]) as u32).unwrap()
            })
            .collect()
    }

    /// 校验超时输出会保留进程在超时前已经写出的 stdout/stderr。
    #[test]
    fn timeout_output_preserves_partial_output_like_legacy_task_output() {
        let output = timeout_output(
            Duration::from_millis(1_000),
            "partial stdout\n".to_string(),
            "partial stderr\n".to_string(),
            1_001,
        );

        assert_eq!(output.stdout, "partial stdout\n");
        assert_eq!(output.stderr, "Command timed out after 1s partial stderr\n");
        assert_eq!(output.exit_code, Some(143));
        assert!(output.timed_out);
    }

    /// 校验 Shell 超时时长显示使用旧版 `formatDuration()` 的默认规则。
    #[test]
    fn timeout_duration_format_matches_legacy_format_duration() {
        assert_eq!(format_duration_like_ts(Duration::from_millis(0)), "0s");
        assert_eq!(format_duration_like_ts(Duration::from_millis(999)), "0s");
        assert_eq!(
            format_duration_like_ts(Duration::from_millis(59_999)),
            "59s"
        );
        assert_eq!(
            format_duration_like_ts(Duration::from_millis(60_000)),
            "1m 0s"
        );
        assert_eq!(
            format_duration_like_ts(Duration::from_millis(3_661_000)),
            "1h 1m 1s"
        );
    }

    /// 校验取消请求不会启动进程。
    #[cfg(windows)]
    #[tokio::test]
    async fn configured_powershell_executes_with_child_environment() {
        let root = std::env::temp_dir();
        let program = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        assert!(program.is_file());
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let mut request = ShellRequest::new(
            ShellKind::PowerShell,
            "Write-Output $env:POEM_RUNTIME_TEST_VALUE",
            root,
        );
        request.env.push((
            "POEM_EXEC_POWERSHELL".into(),
            program.to_string_lossy().into_owned(),
        ));
        request.env.push((
            "POEM_RUNTIME_TEST_VALUE".into(),
            "configured-shell-ok".into(),
        ));
        let output = executor.execute(request).await.unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(output.stdout.contains("configured-shell-ok"));
        assert!(std::env::var_os("POEM_RUNTIME_TEST_VALUE").is_none());
    }

    /// 非终止 PowerShell 错误必须报告非零退出码，而不是伪装成成功。
    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_non_terminating_error_reports_nonzero_exit() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let request = ShellRequest::new(
            ShellKind::PowerShell,
            "Get-Item 'C:\\poem-definitely-missing-path-xyz'",
            root,
        );
        let output = executor.execute(request).await.unwrap();
        assert_ne!(output.exit_code, Some(0), "stderr: {}", output.stderr);
        assert!(!output.stderr.is_empty() || !output.stdout.is_empty());
    }

    /// 带 Microsoft.PowerShell.Core 提供程序前缀的 cwd 必须可以作为工作目录使用。
    #[cfg(windows)]
    #[tokio::test]
    async fn provider_prefixed_cwd_is_normalized_before_spawn() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let prefixed = std::path::PathBuf::from(format!(
            r"Microsoft.PowerShell.Core\FileSystem::{}",
            root.display()
        ));
        let request = ShellRequest::new(ShellKind::PowerShell, "Write-Output ok", prefixed);
        let output = executor.execute(request).await.unwrap();
        assert_eq!(output.exit_code, Some(0), "stderr: {}", output.stderr);
        assert!(output.stdout.contains("ok"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn real_wsl_uses_shared_executor_and_linux_sandbox() {
        if std::env::var("POEM_TEST_WSL").as_deref() != Ok("1") {
            return;
        }
        let root = std::env::temp_dir();
        let mut policy = SandboxPolicy::strict();
        policy.filesystem.level = poem_sandbox::FsAccessLevel::ReadOnly;
        policy.filesystem.readable_roots = vec![root.to_string_lossy().into_owned()];
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_config(
                std::sync::Arc::new(poem_sandbox::SandboxManager::new()),
                policy,
            );
        let mut request = ShellRequest::new(
            ShellKind::Bash,
            "test ! -e /mnt/c/Windows/System32/cmd.exe && printf SHARED_WSL_OK",
            root,
        );
        request.env = vec![
            ("POEM_EXEC_ENVIRONMENT".into(), "wsl".into()),
            ("POEM_WSL_DISTRO".into(), "Ubuntu".into()),
        ];
        let output = executor.execute(request).await.unwrap();
        assert_eq!(output.exit_code, Some(0), "{}", output.stderr);
        assert_eq!(output.stdout, "SHARED_WSL_OK");
    }

    #[test]
    fn explicit_shell_path_does_not_silently_fallback() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let mut request = ShellRequest::new(ShellKind::PowerShell, "echo hello", root.clone());
        request.env.push((
            "POEM_EXEC_POWERSHELL".into(),
            root.join("missing-poem-shell.exe")
                .to_string_lossy()
                .into_owned(),
        ));
        assert!(matches!(
            executor.prepare_command(&request),
            Err(crate::ShellError::InvalidInput { .. })
        ));
        if let Some((program, _)) = ShellKind::PowerShell.try_program_and_args() {
            if program.is_absolute() {
                request.env[0].1 = program.to_string_lossy().into_owned();
                let (_, resolved, args) = executor.prepare_command(&request).unwrap();
                assert_eq!(resolved, program);
                assert!(args.iter().any(|arg| arg == "-NoProfile"));
            }
        }
    }

    #[tokio::test]
    async fn cancelled_request_fails_before_spawn() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let result = executor
            .execute(ShellRequest {
                shell: ShellKind::System,
                command: "echo poemai".to_string(),
                cwd: root,
                env: Vec::new(),
                timeout: Duration::from_secs(1),
                cancelled: true,
                cancellation_token: None,
                capture_output: true,
            })
            .await;
        assert!(matches!(result, Err(crate::ShellError::Cancelled)));
    }

    #[tokio::test]
    async fn runtime_cancellation_kills_process_before_delayed_side_effect() {
        let _process_lock = process_test_lock();
        let root = std::env::temp_dir().join(format!(
            "poem-shell-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join("orphan-marker.txt");
        #[cfg(windows)]
        let (shell, command) = (
            ShellKind::PowerShell,
            format!(
                "Start-Sleep -Seconds 2; Set-Content -LiteralPath '{}' -Value orphan",
                marker.display()
            ),
        );
        #[cfg(not(windows))]
        let (shell, command) = (
            ShellKind::Bash,
            format!("sleep 2; printf orphan > '{}'", marker.display()),
        );
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let token = ShellCancellationToken::new();
        let cancel_token = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel_token.cancel();
        });
        let started = std::time::Instant::now();
        let result = executor
            .execute(
                ShellRequest::new(shell, command, root.clone())
                    .with_timeout(Duration::from_secs(30))
                    .with_cancellation_token(token),
            )
            .await;

        assert!(matches!(result, Err(crate::ShellError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
        tokio::time::sleep(Duration::from_millis(2_300)).await;
        assert!(!marker.exists(), "cancelled process left a running child");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn sandbox_runtime_cancellation_kills_job_before_delayed_side_effect() {
        let _process_lock = process_test_lock();
        let root = std::env::temp_dir().join(format!(
            "poem-shell-sandbox-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join("orphan-marker.txt");
        let command = format!(
            "Start-Sleep -Seconds 2; Set-Content -LiteralPath '{}' -Value orphan",
            marker.display()
        );
        let mut sandbox_policy = SandboxPolicy::relaxed();
        sandbox_policy.network.level = NetworkAccessLevel::Full;
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_options(SandboxExecutionOptions::required(sandbox_policy));
        let token = ShellCancellationToken::new();
        let cancel_token = token.clone();
        let cancellation_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            cancel_token.cancel();
        });
        let started = std::time::Instant::now();

        let result = executor
            .execute(
                ShellRequest::new(ShellKind::PowerShell, command, root.clone())
                    .with_timeout(Duration::from_secs(30))
                    .with_cancellation_token(token),
            )
            .await;
        cancellation_thread.join().unwrap();

        assert!(
            matches!(result, Err(crate::ShellError::Cancelled)),
            "unexpected sandbox cancellation result: {result:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        tokio::time::sleep(Duration::from_millis(2_300)).await;
        assert!(!marker.exists(), "cancelled sandbox left a running child");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn default_windows_sandbox_powershell_writes_in_cwd_and_reports_denials() {
        let _process_lock = process_test_lock();
        let root = std::env::temp_dir().join(format!(
            "poem-shell-cwd-{}-{}'s files",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join(".agents")).unwrap();
        std::fs::write(root.join(".agents/role.md"), "original").unwrap();
        let options = SandboxExecutionOptions::from_resolved_settings(None, &root).unwrap();
        let powershell_ready = options.shell_tools_available(ShellKind::PowerShell);
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_options(options);
        let result = executor.execute(ShellRequest::new(ShellKind::PowerShell,
            "Set-Content -LiteralPath 'ordinary.txt' -Value '中文'; Set-Content -LiteralPath 'disposable.txt' -Value 'remove'; Remove-Item -LiteralPath 'disposable.txt'; Write-Output '中文'; Write-Output $PWD.ProviderPath", root.clone()).with_timeout(Duration::from_secs(15))).await;
        if !powershell_ready {
            assert!(
                matches!(result, Err(crate::ShellError::InvalidInput { .. })),
                "{result:?}"
            );
            assert!(
                !root.join("ordinary.txt").exists(),
                "incompatible PowerShell must not run on the host"
            );
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        let output = result.unwrap();
        assert_eq!(output.exit_code, Some(0), "{output:?}");
        assert!(output.stdout.contains(root.to_str().unwrap()), "{output:?}");
        assert!(std::fs::read(root.join("ordinary.txt")).is_ok());
        assert!(!root.join("disposable.txt").exists());
        assert!(output.stdout.contains("中文"), "{output:?}");
        let denied = executor.execute(ShellRequest::new(ShellKind::PowerShell,
            "Set-Content -LiteralPath '.agents/role.md' -Value 'changed'; Write-Output 'must-not-run'", root.clone()).with_timeout(Duration::from_secs(15))).await.unwrap();
        assert_ne!(denied.exit_code, Some(0), "{denied:?}");
        assert!(!denied.stdout.contains("must-not-run"), "{denied:?}");
        assert_eq!(
            std::fs::read_to_string(root.join(".agents/role.md")).unwrap(),
            "original"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn sandbox_runtime_cmd_fallback_writes_workspace_and_denies_protected_paths() {
        let _process_lock = process_test_lock();
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("work's files");
        std::fs::create_dir_all(root.join(".agents")).unwrap();
        std::fs::write(root.join(".agents/role.md"), "protected").unwrap();
        std::fs::write(fixture.path().join("outside.txt"), "outside").unwrap();
        let options = SandboxExecutionOptions::from_resolved_settings(None, &root).unwrap();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_options(options);
        let result = executor
            .execute(ShellRequest::new(
                ShellKind::Cmd,
                "echo sandbox-runtime-ok>ordinary.txt",
                root.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(result.exit_code, Some(0), "{result:?}");
        assert!(
            std::fs::read_to_string(root.join("ordinary.txt"))
                .unwrap()
                .contains("sandbox-runtime-ok")
        );
        for command in [
            "echo escaped>..\\outside.txt",
            "echo changed>.agents\\role.md",
        ] {
            let result = executor
                .execute(ShellRequest::new(ShellKind::Cmd, command, root.clone()))
                .await
                .unwrap();
            assert_ne!(result.exit_code, Some(0), "{result:?}");
        }
        assert_eq!(
            std::fs::read_to_string(fixture.path().join("outside.txt")).unwrap(),
            "outside"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".agents/role.md")).unwrap(),
            "protected"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn sandbox_runtime_probe_does_not_block_explicitly_authorized_host_commands() {
        let _process_lock = process_test_lock();
        let root = tempfile::tempdir().unwrap();
        let mut options =
            SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap();
        options.fail_if_unavailable = false;
        options.allow_unsandboxed_commands = true;
        options.excluded_commands = vec!["Write-Output*".into()];
        let executor = ShellExecutor::new(
            PathGuard::new([root.path().to_path_buf()]).unwrap(),
            allow_policy(),
        )
        .with_sandbox_options(options);
        let result = executor
            .execute(ShellRequest::new(
                ShellKind::PowerShell,
                "Write-Output authorized-host-ok",
                root.path().to_path_buf(),
            ))
            .await
            .unwrap();
        assert_eq!(result.exit_code, Some(0), "{result:?}");
        assert!(result.stdout.contains("authorized-host-ok"), "{result:?}");
    }

    #[test]
    fn required_sandbox_rejects_missing_backend() {
        let root = std::env::temp_dir();
        let mut executor = ShellExecutor::new(PathGuard::new([root]).unwrap(), allow_policy())
            .with_sandbox_options(SandboxExecutionOptions::required(SandboxPolicy::moderate()));
        executor.sandbox_manager = None;

        let result = executor.sandbox_execution_mode("echo poemai");
        assert!(matches!(
            result,
            Err(crate::ShellError::SandboxUnavailable { .. })
        ));
    }

    #[test]
    fn unavailable_sandbox_allows_downgrade_only_when_explicitly_configured() {
        let root = std::env::temp_dir();
        let mut options = SandboxExecutionOptions::required(SandboxPolicy::moderate());
        options.fail_if_unavailable = false;
        options.allow_unsandboxed_commands = true;
        let mut executor = ShellExecutor::new(PathGuard::new([root]).unwrap(), allow_policy())
            .with_sandbox_options(options);
        executor.sandbox_manager = None;

        match executor.sandbox_execution_mode("echo poemai").unwrap() {
            super::SandboxExecutionMode::DegradedUnsandboxed { reason } => {
                assert!(
                    !reason.is_empty(),
                    "degradation must carry the unavailable reason"
                );
            }
            other => panic!("expected degraded unsandboxed mode, got {other:?}"),
        }
    }

    #[test]
    fn degraded_output_is_marked_in_stderr() {
        let output = ShellOutput {
            exit_code: Some(0),
            stdout: "poemai\n".into(),
            stderr: String::new(),
            timed_out: false,
            duration_ms: 1,
        };
        let marked = mark_degraded_output(output, "no backend");
        assert!(marked.stderr.starts_with(DEGRADED_SANDBOX_NOTICE));
        assert!(marked.stderr.contains("no backend"));
        assert_eq!(marked.stdout, "poemai\n");

        let with_stderr = ShellOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "boom".into(),
            timed_out: false,
            duration_ms: 1,
        };
        let marked = mark_degraded_output(with_stderr, "no backend");
        assert!(marked.stderr.ends_with("\nboom"));
    }

    #[test]
    fn command_summary_for_log_truncates_long_commands() {
        let short = "echo   hi\n there";
        assert_eq!(command_summary_for_log(short), "echo hi there");
        let long = "x".repeat(500);
        let summary = command_summary_for_log(&long);
        assert!(summary.len() < 200, "summary must be bounded");
        assert!(summary.contains("[truncated, 500 chars total]"));
    }

    #[test]
    fn unavailable_sandbox_without_downgrade_permission_is_rejected() {
        let root = std::env::temp_dir();
        let mut options = SandboxExecutionOptions::required(SandboxPolicy::moderate());
        options.fail_if_unavailable = false;
        options.allow_unsandboxed_commands = false;
        let mut executor = ShellExecutor::new(PathGuard::new([root]).unwrap(), allow_policy())
            .with_sandbox_options(options);
        executor.sandbox_manager = None;

        assert!(matches!(
            executor.sandbox_execution_mode("echo poemai"),
            Err(crate::ShellError::SandboxUnavailable { .. })
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_app_container_supports_workspace_restriction() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy())
            .with_sandbox_options(SandboxExecutionOptions::required(
                crate::sandbox_options::SandboxExecutionOptions::from_resolved_settings(
                    Some(&serde_json::json!({ "enabled": true })),
                    &root,
                )
                .unwrap()
                .policy,
            ));

        if executor.is_sandbox_available() {
            assert_eq!(
                executor.sandbox_execution_mode("echo poemai").unwrap(),
                super::SandboxExecutionMode::Sandboxed
            );
        } else {
            let error = executor.sandbox_execution_mode("echo poemai").unwrap_err();
            assert!(matches!(
                error,
                crate::ShellError::SandboxUnavailable { .. }
            ));
            assert!(error.to_string().contains("capability preflight"));
        }
    }

    #[test]
    fn excluded_command_requires_explicit_unsandboxed_permission() {
        let root = std::env::temp_dir();
        let mut options = SandboxExecutionOptions::required(SandboxPolicy::moderate());
        options.excluded_commands = vec!["docker *".to_string()];
        let executor = ShellExecutor::new(PathGuard::new([root]).unwrap(), allow_policy())
            .with_sandbox_options(options);

        assert!(matches!(
            executor.sandbox_execution_mode("docker compose up"),
            Err(crate::ShellError::SandboxUnavailable { .. })
        ));
    }

    #[test]
    fn blocking_kill_process_tree_is_best_effort_for_missing_pid() {
        blocking_kill_process_tree(u32::MAX, ShellKind::Bash);
    }

    /// 校验空命令被拒绝。
    #[tokio::test]
    async fn empty_command_is_rejected() {
        let root = std::env::temp_dir();
        let executor = ShellExecutor::new(PathGuard::new([root.clone()]).unwrap(), allow_policy());
        let result = executor
            .execute(ShellRequest {
                shell: ShellKind::System,
                command: " ".to_string(),
                cwd: root,
                env: Vec::new(),
                timeout: Duration::from_secs(1),
                cancelled: false,
                cancellation_token: None,
                capture_output: true,
            })
            .await;
        assert!(matches!(
            result,
            Err(crate::ShellError::InvalidInput { .. })
        ));
    }

    /// 校验危险命令被拦截（Bash）。
    ///
    /// 输入是包含 `rm -rf /` 的命令；返回值必须是 InvalidInput。
    /// 测试对应旧实现 BashTool 中的危险命令检测。
    #[test]
    fn dangerous_command_is_rejected_bash() {
        assert!(is_dangerous_command("rm -rf /", ShellKind::Bash));
        assert!(is_dangerous_command("rm -rf /*", ShellKind::Bash));
        assert!(is_dangerous_command("mkfs.ext4 /dev/sda", ShellKind::Bash));
        assert!(is_dangerous_command(
            "dd if=/dev/zero of=/dev/sda",
            ShellKind::Bash
        ));
        assert!(is_dangerous_command(":(){:|:&};:", ShellKind::Bash));
        assert!(!is_dangerous_command(
            "curl -s https://example.com",
            ShellKind::Bash
        ));
        assert!(!is_dangerous_command(
            "wget https://example.com/file",
            ShellKind::Bash
        ));
        assert!(!is_dangerous_command("echo hello", ShellKind::Bash));
        assert!(!is_dangerous_command("ls -la", ShellKind::Bash));
        assert!(!is_dangerous_command(
            "grep -rn shutdown src/",
            ShellKind::Bash
        ));
        assert!(!is_dangerous_command(
            "git log --grep=reboot",
            ShellKind::Bash
        ));
        assert!(!is_dangerous_command(
            "echo 'shutdown; reboot'",
            ShellKind::Bash
        ));
        assert!(is_dangerous_command("rm  -rf  /", ShellKind::Bash));
        assert!(is_dangerous_command(
            "echo ok && /sbin/shutdown now",
            ShellKind::Bash
        ));
        assert!(is_dangerous_command("sudo rm -r -f /", ShellKind::Bash));
    }

    /// 校验危险命令被拦截（PowerShell）。
    ///
    /// 输入是包含 `Remove-Item -Recurse -Force C:\` 的命令；返回值必须是 InvalidInput。
    /// 测试对应旧实现 PowerShellTool 中的危险命令检测。
    #[test]
    fn dangerous_command_is_rejected_powershell() {
        assert!(is_dangerous_command(
            "Remove-Item -Recurse -Force C:\\",
            ShellKind::PowerShell
        ));
        assert!(is_dangerous_command("Format-Volume", ShellKind::PowerShell));
        assert!(is_dangerous_command("Stop-Computer", ShellKind::PowerShell));
        assert!(is_dangerous_command(
            "Invoke-Expression",
            ShellKind::PowerShell
        ));
        assert!(!is_dangerous_command(
            "Invoke-WebRequest https://example.com",
            ShellKind::PowerShell
        ));
        assert!(!is_dangerous_command(
            "Start-Process notepad.exe",
            ShellKind::PowerShell
        ));
        assert!(!is_dangerous_command("Get-Process", ShellKind::PowerShell));
        assert!(!is_dangerous_command(
            "Write-Host hello",
            ShellKind::PowerShell
        ));
    }

    /// 校验 Windows PowerShell 高风险删除命令矩阵。
    #[test]
    fn powershell_high_risk_removal_matrix() {
        let destructive = [
            "Remove-Item -Recurse -Force C:\\",
            "Remove-Item C:\\Windows -Recurse",
            "rm -r -fo C:\\Users\\alice",
            "del -Recurse -Force $env:APPDATA",
            "rmdir -Recurse $HOME",
            "ri -Confirm:$false C:\\*",
        ];
        for command in destructive {
            assert!(
                is_dangerous_command(command, ShellKind::PowerShell),
                "{command}"
            );
        }

        let allowed_by_runtime_guard = [
            "Remove-Item .\\target\\tmp.txt",
            "Remove-Item .\\target\\tmp.txt -Force",
            "Get-ChildItem C:\\Windows",
            "Write-Output Remove-Item -Recurse C:\\Windows",
            "Start-Process notepad.exe",
        ];
        for command in allowed_by_runtime_guard {
            assert!(
                !is_dangerous_command(command, ShellKind::PowerShell),
                "{command}"
            );
        }
    }

    /// 校验危险命令检测不区分大小写。
    ///
    /// 输入是大写的危险命令；返回值必须为 true。
    #[test]
    fn dangerous_command_detection_case_insensitive() {
        assert!(is_dangerous_command("RM -RF /", ShellKind::Bash));
        assert!(is_dangerous_command(
            "Remove-Item -Recurse -Force C:\\",
            ShellKind::PowerShell
        ));
    }

    #[test]
    fn effective_shell_kind_matches_windows_program_name() {
        if !cfg!(windows) {
            return;
        }
        assert_eq!(
            super::effective_shell_kind(ShellKind::Bash, std::path::Path::new("powershell.exe"),),
            ShellKind::PowerShell
        );
        assert_eq!(
            super::effective_shell_kind(ShellKind::Bash, std::path::Path::new("pwsh.exe")),
            ShellKind::PowerShell
        );
        assert_eq!(
            super::effective_shell_kind(ShellKind::Bash, std::path::Path::new("cmd.exe")),
            ShellKind::Cmd
        );
        assert_eq!(
            super::effective_shell_kind(
                ShellKind::Bash,
                std::path::Path::new(r"C:\Program Files\Git\bin\bash.exe"),
            ),
            ShellKind::Bash
        );
    }
}
