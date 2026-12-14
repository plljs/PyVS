//! 附件读取命令。

use crate::GuiState;
use crate::error::GuiError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::State;
use tauri_plugin_dialog::DialogExt;

const MAX_ATTACHMENT_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentData {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub content: String,
    pub kind: String,
}

#[tauri::command]
pub fn read_text_attachment(
    path: String,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AttachmentData, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.config.loadFailed", "gui.config.loadFailed", error)
            })?;
    let workspace = crate::commands::config::effective_working_directory_for_session(
        &config.working_directory,
        session_id.as_deref(),
        &state,
    );
    let candidate = resolve_attachment_path(&workspace, &path);
    let canonical = candidate.canonicalize().map_err(|error| {
        GuiError::coded(
            "gui.attachment.invalid_path",
            "gui.attachment.invalidPath",
            error.to_string(),
        )
    })?;

    let workspace = workspace.canonicalize().map_err(|error| {
        GuiError::coded(
            "gui.attachment.workspace_invalid",
            "gui.attachment.workspaceInvalid",
            error.to_string(),
        )
    })?;
    if !canonical.starts_with(&workspace) {
        // A settings toggle cannot authorize arbitrary frontend JavaScript.
        // External reads also require a native decision for this specific file.
        if config.attachment_access_restricted
            || !state
                .app_handle
                .dialog()
                .message(format!(
                    "{}\n\n{}",
                    poem_i18n::t("gui.attachment.confirmExternalRead"),
                    canonical.display()
                ))
                .title("PoemAI")
                .buttons(tauri_plugin_dialog::MessageDialogButtons::YesNo)
                .blocking_show()
        {
            return Err(GuiError::coded(
                "gui.attachment.outside_workspace",
                "gui.attachment.outsideWorkspace",
                workspace.display().to_string(),
            ));
        }
    }

    let root = if canonical.starts_with(&workspace) {
        workspace
    } else {
        canonical.parent().unwrap_or(&canonical).to_path_buf()
    };
    let guarded = poem_permission::PathGuard::new([root])
        .and_then(|guard| guard.with_system_path_access().guard_resolve(&canonical))
        .map_err(|error| {
            GuiError::coded(
                "gui.attachment.invalid_path",
                "gui.attachment.invalidPath",
                error.to_string(),
            )
        })?;

    let metadata = fs::metadata(&canonical).map_err(|error| {
        GuiError::coded(
            "gui.attachment.invalid_path",
            "gui.attachment.invalidPath",
            error.to_string(),
        )
    })?;
    if !metadata.is_file() {
        return Err(GuiError::coded(
            "gui.attachment.not_file",
            "gui.attachment.notFile",
            "attachment path is not a file",
        ));
    }
    let extension = canonical
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => poem_cli::multimodal::audio_mime(&canonical.to_string_lossy()),
    };
    let limit = if mime.is_some_and(|v| v.starts_with("image/")) {
        8 * 1024 * 1024
    } else if !is_likely_text_path(&canonical) {
        20 * 1024 * 1024
    } else {
        MAX_ATTACHMENT_BYTES
    };
    if metadata.len() > limit {
        return Err(GuiError::coded(
            "gui.attachment.too_large",
            "gui.attachment.tooLarge",
            format!("{} KB", MAX_ATTACHMENT_BYTES / 1024),
        )
        .param("limit", MAX_ATTACHMENT_BYTES / 1024));
    }
    if mime.is_none() && !is_likely_text_path(&canonical) {
        return Ok(AttachmentData {
            name: canonical
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: canonical.display().to_string(),
            size: metadata.len(),
            kind: "file".into(),
            content: poem_i18n::t_with_params(
                "gui.text.c2aec00b6e6d",
                &[("p0", &format!("{}", canonical.display()))],
            ),
        });
    }

    let content = if let Some(mime) = mime {
        use base64::Engine;
        let bytes = guarded.read_bytes_limited(limit as usize).map_err(|e| {
            GuiError::coded(
                "gui.attachment.read_failed",
                "gui.attachment.readFailed",
                e.to_string(),
            )
        })?;
        format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    } else {
        guarded
            .read_bytes_limited(limit as usize)
            .and_then(|bytes| {
                String::from_utf8(bytes)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
            })
            .map_err(|error| {
                GuiError::coded(
                    "gui.attachment.read_failed",
                    "gui.attachment.readFailed",
                    error.to_string(),
                )
            })?
    };
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment")
        .to_string();

    Ok(AttachmentData {
        name,
        path: canonical.display().to_string(),
        size: metadata.len(),
        kind: if mime.is_some_and(|v| v.starts_with("audio/")) {
            "audio"
        } else if mime.is_some() {
            "image"
        } else {
            "text"
        }
        .into(),
        content,
    })
}

fn resolve_attachment_path(workspace: &Path, raw_path: &str) -> PathBuf {
    let path = PathBuf::from(raw_path.trim());
    if path.is_absolute() {
        path
    } else {
        workspace.join(path)
    }
}

fn is_likely_text_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()).map(|extension| extension.to_ascii_lowercase()),
        Some(extension) if matches!(
            extension.as_str(),
            "txt"
                | "md"
                | "json"
                | "toml"
                | "yaml"
                | "yml"
                | "rs"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "css"
                | "html"
                | "xml"
                | "csv"
                | "log"
                | "py"
                | "go"
                | "java"
                | "c"
                | "cpp"
                | "h"
                | "hpp"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::resolve_attachment_path;
    use std::path::{Path, PathBuf};

    #[test]
    fn relative_attachment_path_resolves_from_effective_workspace() {
        let workspace = Path::new(r"D:\workspace\poem");
        assert_eq!(
            resolve_attachment_path(workspace, r"docs\note.md"),
            PathBuf::from(r"D:\workspace\poem").join(r"docs\note.md")
        );
    }

    #[test]
    fn absolute_attachment_path_is_preserved() {
        let workspace = Path::new(r"D:\workspace\poem");
        assert_eq!(
            resolve_attachment_path(workspace, r"C:\tmp\note.md"),
            PathBuf::from(r"C:\tmp\note.md")
        );
    }
}

/// File-drop clipboard formats are not exposed by every Windows WebView.
#[tauri::command]
pub async fn clipboard_file_paths() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(|| {
            use std::os::windows::process::CommandExt;
            let output=std::process::Command::new("powershell.exe")
                .args(["-NoProfile","-NonInteractive","-STA","-Command","[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new(); Add-Type -AssemblyName System.Windows.Forms; $items=@([System.Windows.Forms.Clipboard]::GetFileDropList() | Select-Object -First 8); ConvertTo-Json -InputObject $items -Compress"])
                .creation_flags(0x08000000).output().map_err(|e|e.to_string())?;
            if !output.status.success() {return Err(String::from_utf8_lossy(&output.stderr).into_owned());}
            serde_json::from_slice::<Vec<String>>(&output.stdout).map_err(|e|e.to_string())
        }).await.map_err(|e|e.to_string())?
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

#[tauri::command]
pub fn store_binary_attachment(
    name: String,
    data: String,
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<AttachmentData, String> {
    use base64::Engine;
    if data.len() > 28 * 1024 * 1024 {
        return Err(poem_i18n::t("gui.text.37a5dbbf55d9").into());
    }
    if state
        .runtime
        .session_handler
        .get_session(&session_id)
        .is_none()
    {
        return Err(poem_i18n::t("gui.text.dc567990c04c").into());
    }
    let config = crate::commands::config::load_config_internal();
    let workspace = crate::commands::config::effective_working_directory_for_session(
        &config.working_directory,
        Some(&session_id),
        &state,
    );
    let filename = Path::new(&name)
        .file_name()
        .and_then(|v| v.to_str())
        .filter(|v| !v.contains(':'))
        .ok_or(poem_i18n::t("gui.text.f04fa37b940c"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err(poem_i18n::t("gui.text.37a5dbbf55d9").into());
    }
    let directory =
        poem_config::cache_migration::workspace_state_directory(&workspace).join("attachments");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{}-{filename}", uuid::Uuid::new_v4()));
    fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(AttachmentData {
        name: filename.into(),
        path: path.display().to_string(),
        size: bytes.len() as u64,
        kind: "file".into(),
        content: poem_i18n::t_with_params(
            "gui.text.c2aec00b6e6d",
            &[("p0", &format!("{}", path.display()))],
        ),
    })
}
