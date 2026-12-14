use serde::Serialize;
use std::path::Path;

use sidex_workspace::file_ops as ws;

use super::validation::validate_path;

#[derive(Debug, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct FileStat {
    pub size: u64,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub modified: u64,
    pub created: u64,
    pub readonly: bool,
}

fn io_err(path: &str, e: &sidex_workspace::WorkspaceError) -> String {
    format!("{path}: {e}")
}

/// True when a host (Poem) embeds this window: it has no window of its own to close or drag.
#[tauri::command]
pub fn is_embedded() -> bool {
    embedded_mode()
}

/// Launched with `--embedded` by a host that owns this window's position, size and visibility.
pub fn embedded_mode() -> bool {
    std::env::args().skip(1).any(|a| a == "--embedded")
}

/// Folder the host asked to switch to after launch (written to the file named by
/// `SIDEX_FOLDER_REQUEST`). Returns it once, then removes the request.
#[tauri::command]
pub fn take_folder_request() -> Option<String> {
    let file = std::env::var("SIDEX_FOLDER_REQUEST").ok()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let folder = text.trim();
    std::path::Path::new(folder).is_dir().then(|| folder.to_string())
}

/// Folder the host (Poem) asked SideX to open, from `SIDEX_OPEN_FOLDER` or `--folder <dir>`.
#[tauri::command]
pub fn get_startup_folder() -> Option<String> {
    let mut args = std::env::args().skip(1);
    let from_args = loop {
        match args.next() {
            Some(a) if a == "--folder" => break args.next(),
            Some(a) => {
                if let Some(v) = a.strip_prefix("--folder=") {
                    break Some(v.to_string());
                }
            }
            None => break None,
        }
    };
    from_args
        .or_else(|| std::env::var("SIDEX_OPEN_FOLDER").ok())
        .filter(|p| std::path::Path::new(p).is_dir())
}

#[tauri::command]
pub fn get_cwd() -> Result<String, String> {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| e.to_string())
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn read_file(path: String) -> Result<String, String> {
    validate_path(&path)?;
    ws::read_file(Path::new(&path)).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn read_file_bytes(path: String) -> Result<Vec<u8>, String> {
    validate_path(&path)?;
    ws::read_file_bytes(Path::new(&path)).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn write_file(path: String, content: String) -> Result<(), String> {
    validate_path(&path)?;
    ws::write_file(Path::new(&path), &content).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn write_file_bytes(path: String, content: Vec<u8>) -> Result<(), String> {
    validate_path(&path)?;
    ws::write_file_bytes(Path::new(&path), &content).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn read_dir(path: String) -> Result<Vec<DirEntry>, String> {
    validate_path(&path)?;
    let entries = ws::read_dir(Path::new(&path)).map_err(|e| io_err(&path, &e))?;

    Ok(entries
        .into_iter()
        .map(|e| DirEntry {
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            is_file: e.is_file,
            is_symlink: e.is_symlink,
            size: e.size,
            modified: e.modified,
        })
        .collect())
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn stat(path: String) -> Result<FileStat, String> {
    validate_path(&path)?;
    let s = ws::stat(Path::new(&path)).map_err(|e| io_err(&path, &e))?;
    Ok(FileStat {
        size: s.size,
        is_dir: s.is_dir,
        is_file: s.is_file,
        is_symlink: s.is_symlink,
        modified: s.modified,
        created: s.created,
        readonly: s.readonly,
    })
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn mkdir(path: String, recursive: bool) -> Result<(), String> {
    validate_path(&path)?;
    ws::mkdir(Path::new(&path), recursive).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn remove(path: String, recursive: bool) -> Result<(), String> {
    validate_path(&path)?;
    ws::remove(Path::new(&path), recursive).map_err(|e| io_err(&path, &e))
}

#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn rename(old_path: String, new_path: String) -> Result<(), String> {
    validate_path(&old_path)?;
    validate_path(&new_path)?;
    ws::rename(Path::new(&old_path), Path::new(&new_path))
        .map_err(|e| format!("{old_path} -> {new_path}: {e}"))
}

#[allow(clippy::needless_pass_by_value, clippy::unnecessary_wraps)]
#[tauri::command]
pub fn exists(path: String) -> Result<bool, String> {
    validate_path(&path)?;
    Ok(ws::exists(Path::new(&path)))
}
