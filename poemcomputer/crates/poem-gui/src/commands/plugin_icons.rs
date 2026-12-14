//! Package images and per-user overrides. Image overrides never modify plugin packages.
use super::plugin_catalog::Extension;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};
use tauri::{Manager, State};

const MAX_IMAGE_BYTES: u64 = 512 * 1024;
static ICON_WRITE: Mutex<()> = Mutex::new(());

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_IMAGE_BYTES).then_some(bytes)
}
fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"\0\0\x01\0") {
        Some("image/x-icon")
    } else if std::str::from_utf8(bytes).ok().is_some_and(|text| {
        text.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with("<svg")
            || text.trim_start().starts_with("<?xml") && text.contains("<svg")
    }) {
        Some("image/svg+xml")
    } else {
        None
    }
}
fn image_data(bytes: &[u8]) -> Option<String> {
    Some(format!(
        "data:{};base64,{}",
        image_mime(bytes)?,
        STANDARD.encode(bytes)
    ))
}
pub fn package_icon(root: &Path, declared: Option<&str>) -> Option<String> {
    if let Some(value) = declared {
        if let Ok(url) = url::Url::parse(value) {
            if url.scheme() == "https"
                || url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            {
                return Some(url.to_string());
            }
            return None;
        }
        let relative = PathBuf::from(value.replace('\\', "/"));
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return None;
        }
        return local_image(root, &relative).or_else(|| package_icon(root, None));
    }
    [
        "icon.png",
        "icon.svg",
        "icon.webp",
        "icon.jpg",
        "icon.jpeg",
        "icon.gif",
        "icon.ico",
        "assets/icon.png",
        "assets/icon.svg",
        "assets/icon.webp",
    ]
    .iter()
    .find_map(|path| local_image(root, Path::new(path)))
}
fn local_image(root: &Path, relative: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    if !path.starts_with(&root) {
        return None;
    }
    image_data(&read_bounded(&path)?)
}
fn icon_file(directory: &Path, kind: &str, id: &str) -> PathBuf {
    let key = Sha256::digest(format!("{kind}\0{id}").as_bytes());
    directory.join(format!("{key:x}.png"))
}
fn validate_override(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES
        || bytes.len() < 24
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || &bytes[12..16] != b"IHDR"
    {
        return Err("Plugin icon must be a PNG image smaller than 512 KiB".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return Err("Plugin icon dimensions must be between 1 and 512 pixels".into());
    }
    Ok(())
}
pub fn apply_icons(items: &mut [Extension], app: &tauri::AppHandle) -> Result<(), String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-icons");
    apply_directory(items, &directory);
    Ok(())
}
fn apply_directory(items: &mut [Extension], directory: &Path) {
    for item in items {
        if item.icon_url.is_none() {
            if let Some(source) = item.source.as_deref() {
                let path = Path::new(source);
                let root = if path.is_file() {
                    path.parent()
                } else {
                    Some(path)
                };
                item.icon_url = root.and_then(|root| package_icon(root, None));
            }
        }
        if let Some(bytes) = read_bounded(&icon_file(directory, &item.kind, &item.id))
            .filter(|bytes| validate_override(bytes).is_ok())
        {
            item.icon_url = image_data(&bytes);
            item.icon_customized = true;
        }
        apply_directory(&mut item.children, directory);
    }
}
#[tauri::command]
pub async fn set_plugin_icon(
    kind: String,
    id: String,
    icon: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<(), String> {
    let catalog = super::plugin_catalog::list_plugin_catalog(state.clone()).await?;
    if !catalog
        .items
        .iter()
        .any(|item| item.id == id && item.kind == kind)
    {
        return Err("Plugin is not in the current catalog".into());
    }
    let bytes = icon
        .map(|value| {
            if value.len() > (MAX_IMAGE_BYTES as usize * 4 / 3 + 64) {
                return Err("Plugin icon is too large".to_owned());
            }
            let payload = value
                .strip_prefix("data:image/png;base64,")
                .ok_or("Plugin icon must be a PNG data URL")?;
            let bytes = STANDARD
                .decode(payload)
                .map_err(|_| "Invalid plugin icon encoding")?;
            validate_override(&bytes)?;
            Ok::<_, String>(bytes)
        })
        .transpose()?;
    let directory = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-icons");
    store_icon(&directory, &kind, &id, bytes.as_deref())
}
fn store_icon(directory: &Path, kind: &str, id: &str, bytes: Option<&[u8]>) -> Result<(), String> {
    let _guard = ICON_WRITE
        .lock()
        .map_err(|_| "Plugin icon storage lock is unavailable")?;
    if let Some(bytes) = bytes {
        validate_override(bytes)?;
    }
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let path = icon_file(&directory, &kind, &id);
    if let Some(bytes) = bytes {
        let mut file = tempfile::NamedTempFile::new_in(&directory).map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        file.persist(&path).map_err(|e| e.to_string())?;
    } else {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(256u32.to_be_bytes());
        bytes.extend(256u32.to_be_bytes());
        bytes
    }
    #[test]
    fn package_images_are_bounded_and_confined() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("plugin");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("icon.png"), png()).unwrap();
        std::fs::write(temp.path().join("secret.png"), png()).unwrap();
        assert!(
            package_icon(&root, Some("icon.png"))
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert!(package_icon(&root, None).is_some());
        assert!(package_icon(&root, Some("../secret.png")).is_none());
        assert!(package_icon(&root, Some("..\\secret.png")).is_none());
        assert!(package_icon(&root, Some("file:///secret.png")).is_none());
        assert!(package_icon(&root, Some("https://example.com/icon.png")).is_some());
        std::fs::write(root.join("big.png"), vec![0; MAX_IMAGE_BYTES as usize + 1]).unwrap();
        assert_eq!(
            package_icon(&root, Some("big.png")),
            package_icon(&root, None)
        );
        assert!(read_bounded(&root.join("big.png")).is_none());
    }
    #[test]
    fn overrides_replace_persist_and_reset_without_touching_package() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("icons");
        store_icon(&directory, "plugin", "demo", Some(&png())).unwrap();
        let path = icon_file(&directory, "plugin", "demo");
        assert_eq!(std::fs::read(&path).unwrap(), png());
        let mut second = png();
        second[16..20].copy_from_slice(&128u32.to_be_bytes());
        store_icon(&directory, "plugin", "demo", Some(&second)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), second);
        assert!(store_icon(&directory, "plugin", "demo", Some(b"broken")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), second);
        store_icon(&directory, "plugin", "demo", None).unwrap();
        assert!(!path.exists());
        store_icon(&directory, "plugin", "demo", None).unwrap();
    }
    #[test]
    fn override_validation_and_keys() {
        assert!(validate_override(&png()).is_ok());
        assert!(validate_override(b"not an image").is_err());
        let mut bytes = png();
        bytes[16..20].copy_from_slice(&8192u32.to_be_bytes());
        assert!(validate_override(&bytes).is_err());
        let directory = Path::new("icons");
        assert_ne!(
            icon_file(directory, "mcp", "same"),
            icon_file(directory, "skill", "same")
        );
        assert_eq!(
            icon_file(directory, "plugin", "../escape").parent(),
            Some(directory)
        );
    }
}
