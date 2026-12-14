use std::io::Write;
#[tauri::command]
pub fn report_frontend_error(message: String) -> Result<(), String> {
    let directory =
        poem_config::cache_migration::resolve_directory(std::path::Path::new(""), "global-logs")?;
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let path = directory.join("gui-frontend-errors.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = std::fs::rename(&path, directory.join("gui-frontend-errors.previous.log"));
    }
    let message = message.chars().take(16000).collect::<String>();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    writeln!(file, "{} {message}", chrono::Utc::now().to_rfc3339()).map_err(|e| e.to_string())
}
