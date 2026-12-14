//! 读取插件落盘的截图（Computer Use 的虚拟桌面画面）。
//!
//! 截图的保存、命名与清理由插件负责（`${PLUGIN_DATA}/screenshots/`）；这里只提供只读接口：
//! 会话里保存的是文件名，读取时限定在某个插件的 screenshots 目录内，并且只接受 png/jpg。

use std::path::{Path, PathBuf};

const MAX_IMAGE_BYTES: u64 = 24 * 1024 * 1024;
const SCREENSHOT_DIR: &str = "screenshots";

fn mime_for(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        _ => None,
    }
}

/// 插件 id 与文件名都只允许安全字符，杜绝路径穿越。
fn is_safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !value.starts_with('.')
        && !value.contains("..")
}

fn resolve_in(root: &Path, file: &str) -> Option<PathBuf> {
    if !is_safe_name(file) {
        return None;
    }
    let root = std::fs::canonicalize(root).ok()?;
    let candidate = std::fs::canonicalize(root.join(file)).ok()?;
    (candidate.starts_with(&root) && candidate.is_file() && mime_for(&candidate).is_some())
        .then_some(candidate)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotData {
    pub mime_type: String,
    pub data: String,
}

/// 读取 `plugin_id` 插件落盘的一张截图（`file` 为文件名，不含目录）。
#[tauri::command]
pub fn read_plugin_screenshot(plugin_id: String, file: String) -> Result<ScreenshotData, String> {
    use base64::Engine;
    if !is_safe_name(&plugin_id) {
        return Err("invalid plugin id".into());
    }
    let root = poem_plugins::plugin_settings::data_dir(&plugin_id).join(SCREENSHOT_DIR);
    let path = resolve_in(&root, &file).ok_or_else(|| "screenshot not found".to_string())?;
    if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_IMAGE_BYTES {
        return Err("screenshot too large".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(ScreenshotData {
        mime_type: mime_for(&path).unwrap_or("image/png").to_string(),
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_separators_or_dots_are_rejected() {
        for bad in [
            "",
            "../a.png",
            "a/b.png",
            "a\\b.png",
            ".hidden.png",
            "C:x.png",
            "a..png",
        ] {
            assert!(!is_safe_name(bad), "{bad}");
        }
        assert!(is_safe_name("1795-12-3.png"));
    }

    #[test]
    fn only_files_inside_the_root_with_image_extensions_resolve() {
        let root = std::env::temp_dir().join(format!("gui-shot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.png"), [1]).unwrap();
        std::fs::write(root.join("b.txt"), [1]).unwrap();
        assert!(resolve_in(&root, "a.png").is_some());
        assert!(resolve_in(&root, "b.txt").is_none());
        assert!(resolve_in(&root, "missing.png").is_none());
        assert!(resolve_in(&root, "../a.png").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
