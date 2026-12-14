//! Bounded, package-local web assets. Never exposes host files or native modules.
use super::plugin_host::{ensure_enabled, plugin};
use crate::GuiState;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use std::{collections::BTreeMap, io::Read, path::Path};
use tauri::State;
#[derive(Serialize)]
pub struct PageBundle {
    pub html: String,
    pub assets: BTreeMap<String, String>,
}
fn mime(path: &Path) -> Option<&'static str> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "html" => "text/html",
            "js" | "mjs" => "text/javascript",
            "css" => "text/css",
            "json" => "application/json",
            "txt" | "md" => "text/plain",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "ico" => "image/x-icon",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            _ => return None,
        },
    )
}
fn collect(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, String>,
    total: &mut usize,
    visited: &mut usize,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        *visited += 1;
        if *visited > 1024 {
            return Err("Plugin web directory exceeds 1024 entries; ship a built web directory without node_modules".into());
        }
        let raw = entry.path();
        let path = raw.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(root) || entry.file_type().map_err(|e| e.to_string())?.is_symlink() {
            return Err(
                "Plugin web assets cannot contain symlinks or escape the web directory".into(),
            );
        }
        if path.is_dir() {
            collect(root, &path, out, total, visited)?;
            continue;
        }
        let Some(mime) = mime(&path) else {
            continue;
        };
        if out.len() >= 256 {
            return Err("Plugin page exceeds 256 web assets".into());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(|e| e.to_string())?
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        *total += bytes.len();
        if bytes.len() > 4 * 1024 * 1024 || *total > 16 * 1024 * 1024 {
            return Err("Plugin web assets exceed the 4 MiB/file or 16 MiB/page limit".into());
        }
        let name = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        out.insert(
            name,
            format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
        );
    }
    Ok(())
}
fn bundle(root: &Path, entry: &str) -> Result<PageBundle, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let entry = std::path::PathBuf::from(entry.replace('\\', "/"));
    if entry.components().any(|c| {
        !matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        return Err("Page entry must be package-relative".into());
    }
    let path = root.join(entry).canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(&root) || path.extension().and_then(|s| s.to_str()) != Some("html") {
        return Err("Plugin page must be package-local HTML".into());
    }
    let mut html = String::new();
    std::fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut html)
        .map_err(|e| e.to_string())?;
    if html.len() > 4 * 1024 * 1024 {
        return Err("Page exceeds 4 MiB".into());
    }
    let mut assets = BTreeMap::new();
    collect(
        path.parent().ok_or("Invalid web directory")?,
        path.parent().unwrap(),
        &mut assets,
        &mut 0,
        &mut 0,
    )?;
    Ok(PageBundle { html, assets })
}
#[tauri::command(async)]
pub fn load_plugin_page_bundle(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Option<PageBundle>, String> {
    let (plugin, context) = plugin(&state, &plugin_id)?;
    ensure_enabled(&plugin, &context)?;
    let Some(entry) = plugin
        .manifest
        .ui
        .as_ref()
        .and_then(|ui| ui.get("entry"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(None);
    };
    bundle(&plugin.root_dir, entry).map(Some)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn built_assets_are_available_and_host_files_are_not() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("web")).unwrap();
        std::fs::write(
            dir.path().join("web/index.html"),
            "<script src='app.js'></script>",
        )
        .unwrap();
        std::fs::write(dir.path().join("web/app.js"), "window.ready=true").unwrap();
        std::fs::write(dir.path().join("private.txt"), "secret").unwrap();
        let data = bundle(dir.path(), "web/index.html").unwrap();
        assert!(data.assets.contains_key("app.js"));
        assert!(!data.assets.contains_key("private.txt"));
        assert!(bundle(dir.path(), "../outside.html").is_err());
    }
    #[test]
    fn unsupported_native_files_are_not_exposed() {
        assert_eq!(mime(Path::new("host.dll")), None);
        assert_eq!(mime(Path::new("main.tsx")), None);
    }
}
