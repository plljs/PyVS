//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：atomic_write.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::SessionError;
use poem_i18n::t_with_params;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 原子写入临时文件计数器。
///
/// 计数器与进程 ID、时间戳一起组成临时文件名，避免同一目标文件的并发写入互相覆盖临时文件。
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 原子写入文本。
///
/// `path` 是目标文件；`content` 是完整文件内容。
/// 函数先写入临时文件并刷新，再重命名到目标路径。
pub fn atomic_write_text(path: impl AsRef<Path>, content: &str) -> Result<(), SessionError> {
    if crate::private_storage::protected(path.as_ref()) {
        return crate::private_storage::write_text(path, content);
    }
    atomic_write_bytes(path, content.as_bytes())
}

/// 追加一行 JSONL 文本。
///
/// `path` 是目标 JSONL 文件；`line` 是不含末尾换行的单行 JSON 文本。函数按 TS
/// `appendEntryToFile()` 语义创建父目录，并使用 append 模式把完整一行写到文件末尾。
pub fn append_jsonl_line(path: impl AsRef<Path>, line: &str) -> Result<(), SessionError> {
    append_jsonl_content(path, line.as_bytes(), true)
}

/// 追加一段 JSONL 文本。
///
/// `path` 是目标 JSONL 文件；`content` 是已经拼好的多行 JSONL 内容。
/// `append_newline` 控制是否在写入末尾补一个 LF。
pub(crate) fn append_jsonl_content(
    path: impl AsRef<Path>,
    content: &[u8],
    append_newline: bool,
) -> Result<(), SessionError> {
    if path
        .as_ref()
        .file_name()
        .is_some_and(|name| name == "transcript.jsonl")
    {
        let resolved = poem_config::cache_migration::redirected_directory(path.as_ref())
            .map_err(|reason| SessionError::InvalidInput { reason })?;
        return crate::private_storage::append_projection(&resolved, content, append_newline);
    }
    let _storage_guard = poem_config::cache_migration::storage_io_guard()
        .map_err(|reason| SessionError::InvalidInput { reason })?;
    let resolved = poem_config::cache_migration::redirected_directory(path.as_ref())
        .map_err(|reason| SessionError::InvalidInput { reason })?;
    let path = resolved.as_path();
    let parent = path.parent().ok_or_else(|| SessionError::InvalidInput {
        reason: t_with_params("session.jsonlPathMissingParent", &[]),
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        SessionError::io(
            t_with_params("session.createJsonlParentDirFailed", &[]),
            error,
        )
    })?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| {
            SessionError::io(
                t_with_params("session.openJsonlAppendFileFailed", &[]),
                error,
            )
        })?;
    file.write_all(content)
        .and_then(|_| {
            append_newline
                .then_some(())
                .map_or(Ok(()), |_| file.write_all(b"\n"))
        })
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            SessionError::io(t_with_params("session.appendJsonlLineFailed", &[]), error)
        })
}

/// 序列化并追加一个 JSONL value。
pub fn append_jsonl_value(
    path: impl AsRef<Path>,
    value: &serde_json::Value,
) -> Result<(), SessionError> {
    let line = serde_json::to_string(value).map_err(|error| SessionError::InvalidInput {
        reason: t_with_params(
            "session.serializeJsonlLineFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    append_jsonl_line(path, &line)
}

/// 排队并刷新一个 JSONL 值。
///
/// 这是供 TS 调用者使用的同步 Rust 边界，用于将写入操作排入队列后
/// 在返回前需要显式调用 `flushSessionStorage()` 边界的场景。
pub fn enqueue_and_flush_jsonl_value(
    path: impl AsRef<Path>,
    value: &serde_json::Value,
) -> Result<(), SessionError> {
    let mut queue = crate::jsonl_queue::JsonlWriteQueue::new();
    queue.enqueue_value(path, value)?;
    queue.flush()
}

/// 原子写入字节。
///
/// `path` 是目标文件；`content` 是完整文件字节。
/// 函数先写入临时文件并刷新，再重命名到目标路径，并保留目标文件权限和符号链接边界。
pub fn atomic_write_bytes(path: impl AsRef<Path>, content: &[u8]) -> Result<(), SessionError> {
    let _storage_guard = poem_config::cache_migration::storage_io_guard()
        .map_err(|reason| SessionError::InvalidInput { reason })?;
    let resolved = poem_config::cache_migration::redirected_directory(path.as_ref())
        .map_err(|reason| SessionError::InvalidInput { reason })?;
    let requested_path = resolved.as_path();
    let target_path = resolve_symlink_target(requested_path);
    let parent = target_path
        .parent()
        .ok_or_else(|| SessionError::InvalidInput {
            reason: t_with_params("session.targetPathMissingParent", &[]),
        })?;
    fs::create_dir_all(parent).map_err(|error| {
        SessionError::io(t_with_params("session.createParentDirFailed", &[]), error)
    })?;

    let existing_permissions = match fs::metadata(&target_path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(SessionError::io(
                t_with_params("session.readTargetFilePermissionsFailed", &[]),
                error,
            ));
        }
    };
    let temp_path = unique_temp_path(&target_path);

    let write_result = (|| {
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .map_err(|error| {
                    SessionError::io(t_with_params("session.createTempFileFailed", &[]), error)
                })?;
            file.write_all(content).map_err(|error| {
                SessionError::io(t_with_params("session.writeTempFileFailed", &[]), error)
            })?;
            file.sync_all().map_err(|error| {
                SessionError::io(t_with_params("session.syncTempFileFailed", &[]), error)
            })?;
        }

        if let Some(permissions) = existing_permissions {
            fs::set_permissions(&temp_path, permissions).map_err(|error| {
                SessionError::io(
                    t_with_params("session.inheritTargetFilePermissionsFailed", &[]),
                    error,
                )
            })?;
        }

        rename_replace_with_retry(&temp_path, &target_path).map_err(|error| {
            SessionError::io(t_with_params("session.replaceTargetFileFailed", &[]), error)
        })?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }

    write_result
}

/// 替换目标文件的 rename 步骤。
///
/// 在 Windows 上，若其他句柄（读取方、索引器、杀毒软件）以不带 FILE_SHARE_DELETE 的方式打开了目标，
/// rename 可能短暂返回 ERROR_ACCESS_DENIED(5)、ERROR_SHARING_VIOLATION(32) 或 ERROR_LOCK_VIOLATION(33)。
/// 此时按固定退避短暂重试；重试耗尽后返回最后一次的错误。其他平台及其他错误直接返回，不做重试。
fn rename_replace_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const RETRY_DELAYS_MS: [u64; 6] = [10, 20, 40, 80, 160, 320];
        let mut attempt = 0;
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(error)
                    if attempt < RETRY_DELAYS_MS.len()
                        && is_transient_windows_share_error(&error) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

/// 判断是否为 Windows 上可能由并发句柄引起的短暂替换失败。
#[cfg(windows)]
fn is_transient_windows_share_error(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// 解析符号链接目标。
///
/// `path` 是用户请求写入的路径；返回值是实际写入路径。
/// 如果 `path` 不是符号链接或不存在，返回原路径；如果是相对符号链接，则按链接所在目录解析。
fn resolve_symlink_target(path: &Path) -> PathBuf {
    match fs::read_link(path) {
        Ok(link_target) if link_target.is_absolute() => link_target,
        Ok(link_target) => path
            .parent()
            .map(|parent| parent.join(&link_target))
            .unwrap_or(link_target),
        Err(_) => path.to_path_buf(),
    }
}

/// 生成唯一临时文件路径。
///
/// `target_path` 是实际写入目标；返回值位于同一目录，保证后续 rename 尽量保持原子性。
fn unique_temp_path(target_path: &Path) -> PathBuf {
    let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let file_name = target_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("poemai");
    target_path.with_file_name(format!(
        "{file_name}.tmp.{pid}.{timestamp}.{counter}.poemai"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// 创建测试目录。
    ///
    /// `name` 是测试名前缀；返回值是已创建的临时目录。
    fn test_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{name}-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// 校验原子写入保留模型明确传入的混合行尾。
    #[test]
    fn atomic_write_preserves_explicit_line_endings() {
        let root = test_root("poem-session-atomic-line-endings");
        let path = root.join("line-endings.txt");
        let content = "a\r\nb\nc\r\nd";
        atomic_write_text(&path, content).unwrap();
        assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
    }

    /// 校验临时文件名不会使用固定名称遗留在目标旁边。
    #[test]
    fn atomic_write_uses_unique_temp_name_without_fixed_leftover() {
        let root = test_root("poem-session-atomic-temp");
        let path = root.join("file.txt");
        atomic_write_text(&path, "first").unwrap();
        atomic_write_text(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(!root.join("file.tmp-poemai").exists());
    }

    /// 校验写入符号链接时更新链接目标，而不是把链接替换成普通文件。
    #[test]
    fn atomic_write_preserves_symlink_boundary_when_supported() {
        let root = test_root("poem-session-atomic-symlink");
        let target = root.join("target.txt");
        let link = root.join("link.txt");
        fs::write(&target, "old").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link).unwrap();
        }
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(&target, &link).is_err() {
                return;
            }
        }

        atomic_write_text(&link, "new").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_link(&link).unwrap(), target);
    }

    /// 校验目标被其他句柄短暂占用（未共享 FILE_SHARE_DELETE）时，原子写入会在释放后成功。
    #[cfg(windows)]
    #[test]
    fn atomic_write_retries_when_target_is_briefly_held_open() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::Duration;

        let root = test_root("poem-session-atomic-share-retry");
        let path = root.join("held.txt");
        fs::write(&path, "old").unwrap();

        // FILE_SHARE_READ | FILE_SHARE_WRITE: deliberately omits FILE_SHARE_DELETE.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(&path)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });

        atomic_write_text(&path, "new").unwrap();
        releaser.join().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn append_jsonl_line_creates_parent_appends_and_flushes_lines() {
        let root = test_root("poem-session-jsonl-append");
        let path = root.join("nested").join("session.jsonl");

        append_jsonl_line(&path, r#"{"type":"user","text":"one"}"#).unwrap();
        append_jsonl_value(
            &path,
            &serde_json::json!({
                "type": "custom-title",
                "customTitle": "Two",
            }),
        )
        .unwrap();

        let content = fs::read_to_string(&path).unwrap();
        assert!(content.ends_with('\n'));
        let lines: Vec<serde_json::Value> = content
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            lines,
            vec![
                serde_json::json!({"type": "user", "text": "one"}),
                serde_json::json!({"type": "custom-title", "customTitle": "Two"}),
            ]
        );
        let _ = fs::remove_dir_all(root);
    }
}
