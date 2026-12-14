//! 把工具返回的截图落盘，并在结果的 `_meta` 里给出文件路径。
//!
//! 截图只写到 `${PLUGIN_DATA}/screenshots/`（宿主没提供数据目录时不写），客户端据此路径
//! 显示“虚拟桌面”画面，会话里只需保存路径，不必保存 base64。

use base64::Engine as _;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SCREENSHOT_DIR: &str = "screenshots";
/// `_meta` 中的键：本次结果里图像对应的文件列表。
pub const META_KEY: &str = "poemai/screenshotFiles";
/// 目录里最多保留的截图数，超出时删除最旧的。
const MAX_FILES: usize = 300;
/// 截图可能含有屏幕上的敏感内容：超过这个时长的一律删除（24 小时）。
const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
const MAX_BYTES: usize = 24 * 1024 * 1024;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn root() -> Option<PathBuf> {
    std::env::var_os("PLUGIN_DATA").map(|dir| Path::new(&dir).join(SCREENSHOT_DIR))
}

fn extension(mime: &str) -> Option<&'static str> {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        _ => None,
    }
}

fn prune(dir: &Path) {
    prune_at(dir, std::time::SystemTime::now());
}

/// Applies the age and count limits to the screenshot directory. Called at server start-up so
/// files left by an earlier run (which may have been killed before its next save) are removed
/// even when no new screenshot is taken.
pub fn prune_root() {
    if let Some(dir) = root() {
        prune(&dir);
    }
}

fn prune_at(dir: &Path, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    files.sort_by_key(|(time, _)| *time);
    // 先删过期的，再按数量上限删最旧的。
    files.retain(|(time, path)| {
        let expired = now.duration_since(*time).is_ok_and(|age| age > MAX_AGE);
        if expired {
            let _ = std::fs::remove_file(path);
        }
        !expired
    });
    if files.len() > MAX_FILES {
        for (_, path) in files.iter().take(files.len() - MAX_FILES) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// 写一张截图，返回绝对路径；失败返回 `None`（不影响工具本身的结果）。
pub fn save(dir: &Path, mime: &str, base64_data: &str) -> Option<PathBuf> {
    let ext = extension(mime)?;
    if base64_data.len() > MAX_BYTES * 4 / 3 + 8 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(base64_data.trim()).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!(
        "{stamp}-{}-{}.{ext}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).ok()?;
    prune(dir);
    Some(path)
}

/// 为 `content` 里的每个 image 块落盘，返回要写入 `_meta` 的文件描述列表。
pub fn files_for_content(dir: &Path, content: &[Value]) -> Vec<Value> {
    content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|block| {
            let data = block.get("data").and_then(Value::as_str)?;
            let mime = block.get("mimeType").and_then(Value::as_str).unwrap_or("image/png");
            let path = save(dir, mime, data)?;
            Some(json!({"path": path.to_string_lossy(), "mimeType": mime}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cu-shot-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn images_are_written_and_described_while_text_is_ignored() {
        let dir = temp_dir("write");
        let png = base64::engine::general_purpose::STANDARD.encode([0x89, b'P', b'N', b'G', 1, 2, 3]);
        let content = vec![
            json!({"type": "image", "data": png, "mimeType": "image/png"}),
            json!({"type": "text", "text": "hi"}),
        ];
        let files = files_for_content(&dir, &content);
        assert_eq!(files.len(), 1);
        let path = PathBuf::from(files[0]["path"].as_str().unwrap());
        assert!(path.starts_with(&dir) && path.extension().unwrap() == "png");
        assert_eq!(std::fs::read(&path).unwrap().len(), 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_mime_or_data_is_skipped_without_error() {
        let dir = temp_dir("bad");
        for (mime, data) in [("image/svg+xml", "AAAA"), ("image/png", "!!!not base64!!!"), ("image/png", "")] {
            assert!(files_for_content(&dir, &[json!({"type": "image", "data": data, "mimeType": mime})]).is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_files_are_pruned_to_the_limit() {
        let dir = temp_dir("prune");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..(MAX_FILES + 5) {
            std::fs::write(dir.join(format!("{i}.png")), [1]).unwrap();
        }
        prune(&dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), MAX_FILES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_older_than_a_day_are_removed_even_under_the_count_limit() {
        let dir = temp_dir("age");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.png"), [1]).unwrap();
        std::fs::write(dir.join("new.png"), [1]).unwrap();
        let old = std::time::SystemTime::now() - MAX_AGE - std::time::Duration::from_secs(60);
        std::fs::OpenOptions::new().write(true).open(dir.join("old.png")).unwrap().set_modified(old).unwrap();
        prune(&dir);
        assert!(!dir.join("old.png").exists());
        assert!(dir.join("new.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
