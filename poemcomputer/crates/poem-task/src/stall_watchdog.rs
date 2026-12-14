//! Shell 任务停滞检测器。
//!
//! 本模块复刻 TS `LocalShellTask.tsx` 中的 stall watchdog 功能：
//! 当后台 shell 命令长时间无输出且尾部匹配交互提示模式时，
//! 生成通知提醒用户命令可能在等待键盘输入。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// 停滞检测间隔（毫秒）。
pub const STALL_CHECK_INTERVAL_MS: u64 = 5_000;

/// 停滞阈值（毫秒）。
pub const STALL_THRESHOLD_MS: u64 = 45_000;

/// 停滞时读取的尾部字节数。
pub const STALL_TAIL_BYTES: usize = 1024;

/// 交互提示模式列表。
///
/// 这些正则模式匹配常见的交互提示，用于判断命令是否在等待键盘输入。
/// 参考 TS `LocalShellTask.tsx` 中的 `PROMPT_PATTERNS`。
pub const PROMPT_PATTERNS: &[&str] = &[
    r"\(y/n\)",               // (Y/n), (y/N)
    r"\[y/n\]",               // [Y/n], [y/N]
    r"\(yes/no\)",            // (Yes/No)
    r"\bDo you\b.*\?$",       // "Do you want to...?"
    r"\bWould you\b.*\?$",    // "Would you like to...?"
    r"\bShall I\b.*\?$",      // "Shall I proceed?"
    r"\bAre you sure\b.*\?$", // "Are you sure?"
    r"\bReady to\b.*\?$",     // "Ready to continue?"
    r"Press (any key|Enter)", // "Press any key to continue"
    r"Continue\?$",           // "Continue?"
    r"Overwrite\?$",          // "Overwrite?"
];

/// 判断尾部输出是否看起来像交互提示。
///
/// `tail` 是输出内容的尾部；返回 `true` 表示匹配到了提示模式。
pub fn looks_like_prompt(tail: &str) -> bool {
    let last_line = tail.trim_end().lines().last().unwrap_or("");
    for pattern in PROMPT_PATTERNS {
        if let Ok(re) = regex::Regex::new(pattern) {
            if re.is_match(last_line) {
                return true;
            }
        }
    }
    false
}

/// 停滞检测通知。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StallNotification {
    /// 任务 ID。
    pub task_id: String,
    /// 输出文件路径。
    pub output_path: PathBuf,
    /// 任务描述。
    pub description: String,
    /// 工具使用 ID（可选）。
    pub tool_use_id: Option<String>,
    /// 尾部输出内容。
    pub tail_content: String,
}

/// 停滞检测器回调。
pub trait StallWatchdogCallback: Send + Sync {
    /// 当检测到停滞时调用。
    fn on_stall_detected(&self, notification: StallNotification);
}

/// 空操作回调（用于测试）。
#[derive(Debug, Clone)]
pub struct NoopStallCallback;

impl StallWatchdogCallback for NoopStallCallback {
    fn on_stall_detected(&self, _notification: StallNotification) {}
}

/// 停滞检测器配置。
#[derive(Debug, Clone)]
pub struct StallWatchdogConfig {
    /// 检测间隔。
    pub check_interval: Duration,
    /// 停滞阈值。
    pub stall_threshold: Duration,
    /// 尾部读取字节数。
    pub tail_bytes: usize,
}

impl Default for StallWatchdogConfig {
    fn default() -> Self {
        Self {
            check_interval: Duration::from_millis(STALL_CHECK_INTERVAL_MS),
            stall_threshold: Duration::from_millis(STALL_THRESHOLD_MS),
            tail_bytes: STALL_TAIL_BYTES,
        }
    }
}

/// 停滞检测器。
///
/// 检测器定期检查输出文件大小，当文件长时间未增长且尾部匹配
/// 交互提示模式时，触发通知回调。
pub struct StallWatchdog {
    /// 任务 ID。
    task_id: String,
    /// 输出文件路径。
    output_path: PathBuf,
    /// 任务描述。
    description: String,
    /// 工具使用 ID。
    tool_use_id: Option<String>,
    /// 配置。
    config: StallWatchdogConfig,
    /// 取消标志。
    cancelled: Arc<AtomicBool>,
    /// 已触发标志。
    triggered: Arc<AtomicBool>,
    /// 用于在取消时唤醒等待中的检测线程，避免最多等待一个检查周期。
    cancel_signal: Arc<(Mutex<bool>, Condvar)>,
}

impl StallWatchdog {
    /// 创建停滞检测器。
    pub fn new(
        task_id: impl Into<String>,
        output_path: PathBuf,
        description: impl Into<String>,
        tool_use_id: Option<String>,
    ) -> Self {
        Self {
            task_id: task_id.into(),
            output_path,
            description: description.into(),
            tool_use_id,
            config: StallWatchdogConfig::default(),
            cancelled: Arc::new(AtomicBool::new(false)),
            triggered: Arc::new(AtomicBool::new(false)),
            cancel_signal: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    /// 使用自定义配置创建检测器。
    pub fn with_config(
        task_id: impl Into<String>,
        output_path: PathBuf,
        description: impl Into<String>,
        tool_use_id: Option<String>,
        config: StallWatchdogConfig,
    ) -> Self {
        Self {
            task_id: task_id.into(),
            output_path,
            description: description.into(),
            tool_use_id,
            config,
            cancelled: Arc::new(AtomicBool::new(false)),
            triggered: Arc::new(AtomicBool::new(false)),
            cancel_signal: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    /// 启动检测循环。
    ///
    /// 返回一个取消函数，调用它可以停止检测。
    /// 注意：此函数是同步的，不会阻塞；检测在后台线程进行。
    pub fn start<C: StallWatchdogCallback + 'static>(
        &self,
        callback: C,
    ) -> impl FnOnce() + Send + 'static {
        let task_id = self.task_id.clone();
        let output_path = self.output_path.clone();
        let description = self.description.clone();
        let tool_use_id = self.tool_use_id.clone();
        let config = self.config.clone();
        let cancelled = self.cancelled.clone();
        let thread_cancelled = cancelled.clone();
        let triggered = self.triggered.clone();
        let cancel_signal = self.cancel_signal.clone();
        let thread_cancel_signal = cancel_signal.clone();

        let handle = std::thread::spawn(move || {
            let mut last_size: u64 = 0;
            let mut last_growth = std::time::Instant::now();

            while !thread_cancelled.load(Ordering::SeqCst) && !triggered.load(Ordering::SeqCst) {
                let (signal, wake) = &*thread_cancel_signal;
                let cancelled_guard = signal
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let (cancelled_guard, _) = wake
                    .wait_timeout_while(cancelled_guard, config.check_interval, |cancelled| {
                        !*cancelled
                    })
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if *cancelled_guard {
                    break;
                }

                if thread_cancelled.load(Ordering::SeqCst) || triggered.load(Ordering::SeqCst) {
                    break;
                }

                // 检查文件大小
                let current_size = match std::fs::metadata(&output_path) {
                    Ok(meta) => meta.len(),
                    Err(_) => continue, // 文件可能还不存在
                };

                if current_size > last_size {
                    last_size = current_size;
                    last_growth = std::time::Instant::now();
                    continue;
                }

                // 检查是否超过停滞阈值
                if last_growth.elapsed() < config.stall_threshold {
                    continue;
                }

                // 读取尾部内容
                let tail_content = match read_tail(&output_path, config.tail_bytes) {
                    Ok(content) => content,
                    Err(_) => continue,
                };

                // 检查是否匹配提示模式
                if !looks_like_prompt(&tail_content) {
                    // 不是提示，重置计时器继续检测
                    last_growth = std::time::Instant::now();
                    continue;
                }

                // 标记已触发
                triggered.store(true, Ordering::SeqCst);

                // 发送通知
                callback.on_stall_detected(StallNotification {
                    task_id,
                    output_path,
                    description,
                    tool_use_id,
                    tail_content,
                });

                break;
            }
        });

        move || {
            cancelled.store(true, Ordering::SeqCst);
            let (signal, wake) = &*cancel_signal;
            if let Ok(mut cancelled_guard) = signal.lock() {
                *cancelled_guard = true;
                wake.notify_all();
            }
            let _ = handle.join();
        }
    }

    /// 取消检测。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let (signal, wake) = &*self.cancel_signal;
        if let Ok(mut cancelled_guard) = signal.lock() {
            *cancelled_guard = true;
            wake.notify_all();
        }
    }

    /// 检查是否已触发。
    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::SeqCst)
    }

    /// 检查是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// 读取文件尾部内容。
///
/// 用于 stall watchdog 检测文件变化。
fn read_tail(path: &PathBuf, max_bytes: usize) -> std::io::Result<String> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    let mut file = File::open(path)?;
    let size = file.metadata()?.len() as usize;

    let start = if size > max_bytes {
        size - max_bytes
    } else {
        0
    };

    file.seek(SeekFrom::Start(start as u64))?;

    let mut buffer = vec![0u8; size.saturating_sub(start)];
    file.read_exact(&mut buffer)?;

    String::from_utf8(buffer.clone()).or_else(|_| Ok(String::from_utf8_lossy(&buffer).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CapturingCallback(Arc<std::sync::Mutex<Vec<StallNotification>>>);

    impl StallWatchdogCallback for CapturingCallback {
        fn on_stall_detected(&self, notification: StallNotification) {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(notification);
        }
    }

    #[test]
    fn looks_like_prompt_matches_common_patterns() {
        assert!(looks_like_prompt("Continue? (y/n)"));
        assert!(looks_like_prompt("Do you want to proceed?"));
        assert!(looks_like_prompt("Press any key to continue"));
        assert!(looks_like_prompt("Overwrite?"));
        assert!(looks_like_prompt("Are you sure you want to delete?"));
    }

    #[test]
    fn looks_like_prompt_rejects_normal_output() {
        assert!(!looks_like_prompt("Building project..."));
        assert!(!looks_like_prompt("npm install completed"));
        assert!(!looks_like_prompt("Files copied successfully"));
    }

    #[test]
    fn looks_like_prompt_uses_last_line() {
        assert!(looks_like_prompt(
            "Some output\nMore output\nContinue? (y/n)"
        ));
        assert!(!looks_like_prompt("Continue? (y/n)\nMore output"));
    }

    #[test]
    fn stall_notification_contains_required_fields() {
        let notification = StallNotification {
            task_id: "b12345678".to_string(),
            output_path: PathBuf::from("/tmp/output.txt"),
            description: "npm install".to_string(),
            tool_use_id: Some("toolu_123".to_string()),
            tail_content: "Continue? (y/n)".to_string(),
        };
        assert_eq!(notification.task_id, "b12345678");
        assert_eq!(notification.description, "npm install");
    }

    #[test]
    fn stall_watchdog_config_defaults_match_ts() {
        let config = StallWatchdogConfig::default();
        assert_eq!(
            config.check_interval,
            Duration::from_millis(STALL_CHECK_INTERVAL_MS)
        );
        assert_eq!(
            config.stall_threshold,
            Duration::from_millis(STALL_THRESHOLD_MS)
        );
        assert_eq!(config.tail_bytes, STALL_TAIL_BYTES);
    }

    #[test]
    fn stall_watchdog_thread_detects_prompt_and_returns_real_notification() {
        let path = std::env::temp_dir().join(format!(
            "poem-stall-watchdog-{}.output",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, "Continue? (y/n)").unwrap();
        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        let watchdog = StallWatchdog::with_config(
            "task-1",
            path.clone(),
            "interactive command",
            Some("tool-1".to_string()),
            StallWatchdogConfig {
                check_interval: Duration::from_millis(5),
                stall_threshold: Duration::from_millis(10),
                tail_bytes: 128,
            },
        );
        let stop = watchdog.start(CapturingCallback(captured.clone()));
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !watchdog.is_triggered() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        stop();
        let notifications = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].task_id, "task-1");
        assert!(notifications[0].tail_content.contains("Continue?"));
        let _ = std::fs::remove_file(path);
    }
}
