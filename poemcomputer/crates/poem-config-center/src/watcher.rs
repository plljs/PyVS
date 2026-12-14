//! 配置文件热重载监视器。

use crate::error::ConfigResult;
use crate::store::ConfigStore;
use notify::{Event, EventKind, RecursiveMode, Watcher, event::ModifyKind};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{info, warn};

/// 配置文件监视器。
pub struct ConfigWatcher {
    /// 待更新的配置存储。
    store: Arc<ConfigStore>,
    /// 待监视的文件路径。
    watched_files: Vec<String>,
}

impl ConfigWatcher {
    /// 创建新的配置监视器。
    pub fn new(store: Arc<ConfigStore>) -> Self {
        Self {
            store,
            watched_files: Vec::new(),
        }
    }

    /// 添加待监视的文件。
    pub fn watch_file(mut self, path: impl Into<String>) -> Self {
        self.watched_files.push(path.into());
        self
    }

    /// 开始监视配置变更。
    pub async fn start(self) -> ConfigResult<()> {
        if self.watched_files.is_empty() {
            warn!("No files to watch for configuration changes");
            return Ok(());
        }

        let (tx, mut rx) = mpsc::channel(256);
        let store = self.store.clone();

        // Create the watcher
        let mut watcher =
            notify::recommended_watcher(move |res: Result<Event, notify::Error>| match res {
                Ok(event) => {
                    if matches!(event.kind, EventKind::Modify(ModifyKind::Data(_))) {
                        for path in &event.paths {
                            if let Err(e) = tx.blocking_send(path.clone()) {
                                warn!("Failed to send change notification: {}", e);
                            }
                        }
                    }
                }
                Err(e) => warn!("Watch error: {}", e),
            })
            .map_err(|e| crate::error::ConfigError::Watch(e.to_string()))?;

        // Watch all files
        for file_path in &self.watched_files {
            let path = Path::new(file_path);
            // Watch the directory containing config file
            watcher
                .watch(
                    path.parent().unwrap_or(Path::new(".")),
                    RecursiveMode::NonRecursive,
                )
                .map_err(|e| crate::error::ConfigError::Watch(e.to_string()))?;
            info!("Watching config file: {}", file_path);
        }

        // Process change events
        while let Some(path) = rx.recv().await {
            let path_str = path.to_string_lossy().to_string();

            // Check if this is one of our watched files
            if self.watched_files.contains(&path_str) {
                info!("Configuration file changed: {}", path_str);

                // Reload configuration
                if path_str.ends_with(".json") {
                    match store.load_from_json(&path_str).await {
                        Ok(()) => info!("Configuration reloaded from: {}", path_str),
                        Err(e) => warn!("Failed to reload configuration: {}", e),
                    }
                } else if path_str.ends_with(".toml") {
                    match store.load_from_toml(&path_str).await {
                        Ok(()) => info!("Configuration reloaded from: {}", path_str),
                        Err(e) => warn!("Failed to reload configuration: {}", e),
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_watcher_creation() {
        let store = Arc::new(ConfigStore::new());
        let watcher = ConfigWatcher::new(store).watch_file("/tmp/test.json");

        assert_eq!(watcher.watched_files.len(), 1);
    }
}
