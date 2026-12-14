//! 技能热重载监视器。
//!
//! 提供文件系统监视功能，用于自动重新加载技能。
//!
//! # 示例
//!
//! ```rust,ignore
//! use poem_skills::watcher::SkillWatcher;
//!
//! let watcher = SkillWatcher::new("./skills", |event| {
//!     tracing::info!("Skill changed: {:?}", event.path);
//! });
//!
//! // 监视器在后台运行，发生变化时调用回调
//! // 自动清除技能缓存并触发重新加载
//! ```

#[cfg(feature = "hot-reload")]
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// 技能变更事件。
#[derive(Debug, Clone)]
pub struct SkillChangeEvent {
    /// 发生变更的路径。
    pub path: PathBuf,
    /// 变更类型。
    pub change_type: SkillChangeType,
}

/// 文件系统变更类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillChangeType {
    /// 文件或目录被创建。
    Created,
    /// 文件被修改。
    Modified,
    /// 文件或目录被删除。
    Deleted,
    /// 其他任何变更。
    Other,
}

/// 技能变更回调类型。
pub type SkillChangeCallback = Arc<dyn Fn(SkillChangeEvent) + Send + Sync>;

/// 技能文件系统监视器，用于热重载。
///
/// 监视目录中的变更，并在技能文件被修改时触发回调。
#[cfg(feature = "hot-reload")]
pub struct SkillWatcher {
    /// The underlying notify watcher.
    _watcher: RecommendedWatcher,
    /// The watched directory.
    watched_path: PathBuf,
}

#[cfg(feature = "hot-reload")]
impl SkillWatcher {
    /// 创建新的技能监视器。
    ///
    /// # 参数
    ///
    /// * `path` - 要监视技能变更的目录。
    /// * `callback` - 技能变更时调用的函数。
    ///
    /// # 示例
    ///
    /// ```rust,ignore
    /// let watcher = SkillWatcher::new("./skills", |event| {
    ///     tracing::info!("Skill changed: {:?}", event);
    /// });
    /// ```
    pub fn new(
        path: impl Into<PathBuf>,
        callback: SkillChangeCallback,
    ) -> Result<Self, SkillWatcherError> {
        let path = path.into();

        // Create the watcher
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res {
                // 过滤相关变更
                if let Some(change_type) = Self::classify_event(&event) {
                    // 检查是否为技能文件（.md、.toml 或技能目录）
                    for path in &event.paths {
                        if Self::is_skill_path(path) {
                            let change_event = SkillChangeEvent {
                                path: path.clone(),
                                change_type,
                            };
                            callback(change_event);
                        }
                    }
                }
            }
        })
        .map_err(|e| SkillWatcherError::WatcherCreation(e.to_string()))?;

        // Start watching
        watcher
            .watch(&path, RecursiveMode::Recursive)
            .map_err(|e| SkillWatcherError::WatchFailed(e.to_string()))?;

        Ok(Self {
            _watcher: watcher,
            watched_path: path,
        })
    }

    /// 创建带防抖功能的监视器。
    ///
    /// 防抖机制可防止快速连续变更触发多次回调。
    pub fn with_debounce(
        path: impl Into<PathBuf>,
        callback: SkillChangeCallback,
        debounce_ms: u64,
    ) -> Result<Self, SkillWatcherError> {
        let callback_with_debounce = Self::create_debounced_callback(callback, debounce_ms)?;
        Self::new(path, callback_with_debounce)
    }

    /// 停止监视。
    pub fn stop(self) {
        // 丢弃监视器，停止监视
    }

    /// 获取被监视的路径。
    pub fn watched_path(&self) -> &std::path::Path {
        &self.watched_path
    }

    /// 将事件分类为变更类型。
    fn classify_event(event: &Event) -> Option<SkillChangeType> {
        match event.kind {
            EventKind::Create(_) => Some(SkillChangeType::Created),
            EventKind::Modify(_) => Some(SkillChangeType::Modified),
            EventKind::Remove(_) => Some(SkillChangeType::Deleted),
            EventKind::Any => Some(SkillChangeType::Other),
            _ => None,
        }
    }

    /// 检查路径是否为技能文件/目录。
    fn is_skill_path(path: &std::path::Path) -> bool {
        // 检查技能文件
        if let Some(ext) = path.extension() {
            let ext = ext.to_string_lossy().to_ascii_lowercase();
            if ext == "md" || ext == "toml" {
                // Check if it's a skill.md or skill.toml (case-insensitive, matching discovery's SKILL.md)
                if let Some(filename) = path.file_name() {
                    let name = filename.to_string_lossy().to_ascii_lowercase();
                    return name == "skill.md" || name == "skill.toml";
                }
            }
        }

        // Check if it's a skill directory (contains skill.md or skill.toml)
        if path.is_dir() {
            return path.join("skill.md").exists() || path.join("skill.toml").exists();
        }

        false
    }

    /// 创建防抖回调。
    fn create_debounced_callback(
        callback: SkillChangeCallback,
        debounce_ms: u64,
    ) -> Result<SkillChangeCallback, SkillWatcherError> {
        let (sender, receiver) = std::sync::mpsc::channel::<SkillChangeEvent>();
        std::thread::Builder::new()
            .name("poem-skill-watch-debounce".to_string())
            .spawn(move || {
                let delay = std::time::Duration::from_millis(debounce_ms.max(1));
                while let Ok(first) = receiver.recv() {
                    let mut latest = first;
                    loop {
                        match receiver.recv_timeout(delay) {
                            Ok(next) => latest = next,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                callback(latest);
                                break;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                callback(latest);
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|error| SkillWatcherError::WatcherCreation(error.to_string()))?;

        Ok(Arc::new(move |event: SkillChangeEvent| {
            let _ = sender.send(event);
        }))
    }
}

/// 技能监视器错误类型。
///
/// 错误码占用 poem-skills watcher 子范围 0xP0001071–0xP0001072；
/// `error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum SkillWatcherError {
    /// 创建监视器失败。
    #[error("[0xP0001071] Failed to create watcher: {0}")]
    WatcherCreation(String),

    /// 启动监视失败。
    #[error("[0xP0001072] Failed to watch path: {0}")]
    WatchFailed(String),
}

impl SkillWatcherError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::WatcherCreation(_) => "0xP0001071",
            Self::WatchFailed(_) => "0xP0001072",
        }
    }
}

/// 全局技能监视器状态。
#[cfg(feature = "hot-reload")]
pub static SKILL_WATCHERS: once_cell::sync::Lazy<Mutex<HashMap<PathBuf, SkillWatcher>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

static SKILL_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 每次防抖技能变更后递增的单调递增代次计数。
pub fn skill_generation() -> u64 {
    SKILL_GENERATION.load(Ordering::Acquire)
}

/// 开始监视技能目录。
#[cfg(feature = "hot-reload")]
pub fn start_watching(
    path: impl Into<PathBuf>,
    callback: SkillChangeCallback,
) -> Result<(), SkillWatcherError> {
    let path = path.into();
    let key = std::fs::canonicalize(&path).unwrap_or(path);
    let mut watchers = SKILL_WATCHERS.lock();
    if watchers.contains_key(&key) {
        return Ok(());
    }
    let callback = Arc::new(move |event| {
        SKILL_GENERATION.fetch_add(1, Ordering::AcqRel);
        callback(event);
    });
    let watcher = SkillWatcher::with_debounce(&key, callback, 150)?;
    watchers.insert(key, watcher);
    Ok(())
}

/// 停止全局技能监视器（清空所有监视路径）。
#[cfg(feature = "hot-reload")]
pub fn stop_watching() {
    SKILL_WATCHERS.lock().clear();
}

/// 停止监视指定路径并从全局 map 移除，返回该路径此前是否处于监视中。
///
/// 路径按 `start_watching` 相同的规则规范化（canonicalize），因此可传入原始路径。
#[cfg(feature = "hot-reload")]
pub fn stop_watching_path(path: impl Into<PathBuf>) -> bool {
    let path = path.into();
    let key = std::fs::canonicalize(&path).unwrap_or(path);
    SKILL_WATCHERS.lock().remove(&key).is_some()
}

/// 当前是否正在监视指定路径。
#[cfg(feature = "hot-reload")]
pub fn is_watching(path: impl Into<PathBuf>) -> bool {
    let path = path.into();
    let key = std::fs::canonicalize(&path).unwrap_or(path);
    SKILL_WATCHERS.lock().contains_key(&key)
}

#[cfg(test)]
#[cfg(feature = "hot-reload")]
mod tests {
    use super::*;

    #[test]
    fn test_skill_change_event() {
        let event = SkillChangeEvent {
            path: PathBuf::from("skills/test-skill/skill.md"),
            change_type: SkillChangeType::Modified,
        };

        assert_eq!(event.change_type, SkillChangeType::Modified);
    }

    #[test]
    fn test_is_skill_path() {
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("skill.md")));
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("skill.toml")));
        assert!(!SkillWatcher::is_skill_path(&PathBuf::from("other.md")));
    }

    #[test]
    fn test_is_skill_path_is_case_insensitive() {
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("SKILL.md")));
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("Skill.md")));
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("skill.md")));
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("skill.toml")));
        assert!(SkillWatcher::is_skill_path(&PathBuf::from("SKILL.TOML")));
        assert!(!SkillWatcher::is_skill_path(&PathBuf::from("README.md")));
        assert!(!SkillWatcher::is_skill_path(&PathBuf::from("notes.toml")));
    }

    #[test]
    fn test_classify_event() {
        let event = notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any));
        assert_eq!(
            SkillWatcher::classify_event(&event),
            Some(SkillChangeType::Modified)
        );
    }

    /// 全局 map 在同一测试二进制内共享，涉及它的测试需串行。
    static GLOBAL_WATCHER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn stop_watching_path_removes_only_that_entry_from_map() {
        let _guard = GLOBAL_WATCHER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stop_watching();
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        start_watching(root.path(), Arc::new(|_| {})).unwrap();
        start_watching(other.path(), Arc::new(|_| {})).unwrap();
        assert!(is_watching(root.path()));
        assert!(is_watching(other.path()));

        assert!(stop_watching_path(root.path()));
        assert!(!is_watching(root.path()), "stopped path must leave the map");
        assert!(is_watching(other.path()), "other paths must keep watching");
        assert!(!stop_watching_path(root.path()), "second stop is a no-op");

        stop_watching();
        assert!(!is_watching(other.path()));
    }

    #[test]
    fn global_watcher_advances_generation_after_real_file_change() {
        let _guard = GLOBAL_WATCHER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stop_watching();
        let root = tempfile::tempdir().unwrap();
        let skill_dir = root.path().join("example");
        std::fs::create_dir_all(&skill_dir).unwrap();
        let initial = skill_generation();
        start_watching(root.path(), Arc::new(|_| {})).unwrap();
        std::fs::write(skill_dir.join("skill.md"), "# Example").unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while skill_generation() == initial && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(skill_generation() > initial);
        stop_watching();
    }
}
