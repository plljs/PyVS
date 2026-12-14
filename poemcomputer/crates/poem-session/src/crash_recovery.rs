//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：crash_recovery.rs
//! 作者：JensenLi
//! 时间：2026/6

//! Crash 恢复处理。
//!
//! 对齐 TS 中的 crash recovery 概念：在进程异常终止时保存恢复指针，
//! 下次启动时检测并恢复中断的会话。
//!
//! 支持的信号：SIGINT (Ctrl+C)、SIGTERM、SIGHUP（Unix）。
//! Windows 平台使用 Ctrl+C 处理。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Recovery 指针文件名。
pub const RECOVERY_POINTER_FILE: &str = ".poemai/recovery_pointer.json";

/// Recovery 指针持久化格式。
///
/// 记录崩溃时的会话状态，用于下次启动恢复。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryPointer {
    /// 会话 ID。
    pub session_id: String,
    /// Transcript 文件路径。
    pub transcript_path: PathBuf,
    /// 创建时间。
    pub timestamp: DateTime<Utc>,
    /// 工作目录（可选）。
    pub working_directory: Option<PathBuf>,
    /// 模型名称（可选）。
    pub model: Option<String>,
    /// 额外元数据（可选）。
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

impl RecoveryPointer {
    /// 创建新的 Recovery 指针。
    pub fn new(session_id: impl Into<String>, transcript_path: PathBuf) -> Self {
        Self {
            session_id: session_id.into(),
            transcript_path,
            timestamp: Utc::now(),
            working_directory: None,
            model: None,
            metadata: serde_json::Map::new(),
        }
    }

    /// 设置工作目录。
    pub fn with_working_directory(mut self, path: PathBuf) -> Self {
        self.working_directory = Some(path);
        self
    }

    /// 设置模型名称。
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// 添加元数据。
    pub fn with_metadata(mut self, key: &str, value: serde_json::Value) -> Self {
        self.metadata.insert(key.to_string(), value);
        self
    }

    /// 序列化为 JSON。
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// 从 JSON 反序列化。
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// 保存到文件。
    pub fn save(&self, path: &PathBuf) -> std::io::Result<()> {
        let json = self
            .to_json()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::create_dir_all(path.parent().unwrap_or(path))?;
        std::fs::write(path, json)
    }

    /// 从文件加载。
    pub fn load(path: &PathBuf) -> std::io::Result<Self> {
        let json = std::fs::read_to_string(path)?;
        Self::from_json(&json).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// 删除恢复指针文件。
    pub fn delete(path: &PathBuf) -> std::io::Result<()> {
        if path.exists() {
            std::fs::remove_file(path)
        } else {
            Ok(())
        }
    }
}

/// Crash 恢复处理器。
///
/// 安装信号处理器，在进程终止时保存恢复指针。
/// 使用原子标志防止重复处理。
pub struct CrashRecoveryHandler {
    /// Recovery 指针文件路径。
    recovery_pointer_path: PathBuf,
    /// 当前会话 ID。
    session_id: String,
    /// Transcript 文件路径。
    transcript_path: PathBuf,
    /// 工作目录。
    working_directory: Option<PathBuf>,
    /// 模型名称。
    model: Option<String>,
    /// 是否已安装处理器。
    registration: std::sync::Mutex<Option<crate::interrupt::InterruptRegistration>>,
    /// 是否已触发。
    triggered: Arc<AtomicBool>,
}

impl CrashRecoveryHandler {
    /// 创建新的 Crash 恢复处理器。
    pub fn new(
        recovery_pointer_path: PathBuf,
        session_id: impl Into<String>,
        transcript_path: PathBuf,
    ) -> Self {
        Self {
            recovery_pointer_path,
            session_id: session_id.into(),
            transcript_path,
            working_directory: None,
            model: None,
            registration: std::sync::Mutex::new(None),
            triggered: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 设置工作目录。
    pub fn with_working_directory(mut self, path: PathBuf) -> Self {
        self.working_directory = Some(path);
        self
    }

    /// 设置模型名称。
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Subscribe to the shared process handler for this query's lifetime.
    /// Cancellation runs after the recovery pointer has been saved; the caller
    /// can then persist terminal events before returning from the process.
    pub fn install_with_cancellation(
        &self,
        cancel: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<()> {
        let mut registration = self.registration.lock().unwrap_or_else(|e| e.into_inner());
        if registration.is_some() {
            return Ok(());
        }
        let recovery_pointer_path = self.recovery_pointer_path.clone();
        let session_id = self.session_id.clone();
        let transcript_path = self.transcript_path.clone();
        let working_directory = self.working_directory.clone();
        let model = self.model.clone();
        let triggered = self.triggered.clone();
        *registration = Some(crate::interrupt::register_interrupt_handler(move || {
            if !triggered.swap(true, Ordering::SeqCst) {
                let pointer = RecoveryPointer {
                    session_id: session_id.clone(),
                    transcript_path: transcript_path.clone(),
                    timestamp: Utc::now(),
                    working_directory: working_directory.clone(),
                    model: model.clone(),
                    metadata: serde_json::Map::new(),
                };
                if let Err(error) = pointer.save(&recovery_pointer_path) {
                    eprintln!("[crash-recovery] Failed to save recovery pointer: {error}");
                }
            }
            cancel();
        })?);
        Ok(())
    }

    /// Install recovery recording without a cancellation callback.
    pub fn install(&self) -> std::io::Result<()> {
        self.install_with_cancellation(|| {})
    }

    /// Whether this operation received an interrupt.
    pub fn was_interrupted(&self) -> bool {
        self.triggered.load(Ordering::SeqCst)
    }

    /// 清理恢复指针（正常退出时调用）。
    pub fn cleanup(&self) -> std::io::Result<()> {
        self.registration
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if RecoveryPointer::load(&self.recovery_pointer_path)
            .is_ok_and(|pointer| pointer.session_id == self.session_id)
        {
            RecoveryPointer::delete(&self.recovery_pointer_path)
        } else {
            Ok(())
        }
    }

    /// 检查是否存在恢复指针。
    pub fn check_recovery(base_path: &PathBuf) -> Option<RecoveryPointer> {
        let recovery_path = base_path.join(RECOVERY_POINTER_FILE);
        if recovery_path.exists() {
            RecoveryPointer::load(&recovery_path).ok()
        } else {
            None
        }
    }

    /// 获取恢复指针文件路径。
    pub fn recovery_path(&self) -> &PathBuf {
        &self.recovery_pointer_path
    }
}

/// 检查并加载恢复指针。
///
/// 如果存在恢复指针文件，加载并返回。调用者负责决定是否恢复。
pub fn check_crash_recovery(base_path: &PathBuf) -> Option<RecoveryPointer> {
    let recovery_path = base_path.join(RECOVERY_POINTER_FILE);
    if recovery_path.exists() {
        match RecoveryPointer::load(&recovery_path) {
            Ok(pointer) => {
                // 删除恢复指针文件，防止重复恢复
                let _ = RecoveryPointer::delete(&recovery_path);
                Some(pointer)
            }
            Err(e) => {
                // A truncated pointer can be left behind by a hard process
                // termination. It is not actionable recovery data; remove it
                // so every subsequent GUI start does not report the same error.
                let _ = RecoveryPointer::delete(&recovery_path);
                if std::fs::metadata(&recovery_path).is_ok() {
                    eprintln!("[crash-recovery] Ignoring invalid recovery pointer: {}", e);
                }
                None
            }
        }
    } else {
        None
    }
}

/// 清理恢复指针文件。
pub fn clear_recovery_pointer(base_path: &PathBuf) -> std::io::Result<()> {
    let recovery_path = base_path.join(RECOVERY_POINTER_FILE);
    RecoveryPointer::delete(&recovery_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn interrupt_records_current_session_and_cancels_without_exiting() {
        let directory = tempdir().unwrap();
        let recovery = directory.path().join("recovery.json");
        for session in ["first", "second"] {
            let transcript = directory.path().join(session).join("transcript.poemai.txt");
            let handler = CrashRecoveryHandler::new(recovery.clone(), session, transcript.clone());
            let cancelled = Arc::new(AtomicBool::new(false));
            let signal_cancelled = cancelled.clone();
            handler
                .install_with_cancellation(move || {
                    signal_cancelled.store(true, Ordering::SeqCst);
                })
                .unwrap();
            handler.install().unwrap();
            crate::interrupt::dispatch_for_test();
            assert!(cancelled.load(Ordering::SeqCst));
            assert!(handler.was_interrupted());
            let pointer = RecoveryPointer::load(&recovery).unwrap();
            assert_eq!(pointer.session_id, session);
            assert_eq!(pointer.transcript_path, transcript);
            handler.cleanup().unwrap();
            drop(handler);
            crate::interrupt::dispatch_for_test();
            assert!(
                !recovery.exists(),
                "completed query must not recreate its pointer"
            );
        }
    }

    #[test]
    fn recovery_pointer_serialization() {
        let pointer =
            RecoveryPointer::new("session-123", PathBuf::from("/path/to/transcript.jsonl"))
                .with_working_directory(PathBuf::from("/workspace"))
                .with_model("claude-sonnet-4");

        let json = pointer.to_json().unwrap();
        let parsed = RecoveryPointer::from_json(&json).unwrap();

        assert_eq!(parsed.session_id, "session-123");
        assert_eq!(
            parsed.transcript_path,
            PathBuf::from("/path/to/transcript.jsonl")
        );
        assert_eq!(parsed.working_directory, Some(PathBuf::from("/workspace")));
        assert_eq!(parsed.model, Some("claude-sonnet-4".to_string()));
    }

    #[test]
    fn recovery_pointer_save_and_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("recovery_pointer.json");

        let pointer = RecoveryPointer::new("session-456", PathBuf::from("/transcript.jsonl"));
        pointer.save(&path).unwrap();

        assert!(path.exists());
        let loaded = RecoveryPointer::load(&path).unwrap();
        assert_eq!(loaded.session_id, "session-456");
    }

    #[test]
    fn recovery_pointer_delete() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("recovery_pointer.json");

        let pointer = RecoveryPointer::new("session-789", PathBuf::from("/transcript.jsonl"));
        pointer.save(&path).unwrap();
        assert!(path.exists());

        RecoveryPointer::delete(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn check_crash_recovery_returns_none_when_no_file() {
        let dir = tempdir().unwrap();
        let result = check_crash_recovery(&dir.path().to_path_buf());
        assert!(result.is_none());
    }

    #[test]
    fn check_crash_recovery_loads_and_deletes() {
        let dir = tempdir().unwrap();
        let base_path = dir.path().to_path_buf();
        let recovery_path = base_path.join(RECOVERY_POINTER_FILE);

        let pointer = RecoveryPointer::new("session-abc", PathBuf::from("/transcript.jsonl"));
        pointer.save(&recovery_path).unwrap();
        assert!(recovery_path.exists());

        let loaded = check_crash_recovery(&base_path);
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap().session_id, "session-abc");

        // 文件应被删除
        assert!(!recovery_path.exists());
    }

    #[test]
    fn check_crash_recovery_discards_truncated_pointer() {
        let dir = tempdir().unwrap();
        let base_path = dir.path().to_path_buf();
        let recovery_path = base_path.join(RECOVERY_POINTER_FILE);
        std::fs::create_dir_all(recovery_path.parent().unwrap()).unwrap();
        std::fs::write(&recovery_path, b"").unwrap();

        assert!(check_crash_recovery(&base_path).is_none());
        assert!(!recovery_path.exists());
    }
}
