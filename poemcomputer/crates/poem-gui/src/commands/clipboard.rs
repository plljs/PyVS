//! 原生剪贴板命令。

use crate::error::GuiError;

#[tauri::command]
pub fn read_clipboard_text() -> Result<String, GuiError> {
    let mut clipboard = arboard::Clipboard::new().map_err(|error| {
        GuiError::coded(
            "gui.clipboard.open_failed",
            "gui.clipboard.openFailed",
            error.to_string(),
        )
    })?;
    clipboard.get_text().map_err(|error| {
        GuiError::coded(
            "gui.clipboard.read_failed",
            "gui.clipboard.readFailed",
            error.to_string(),
        )
    })
}

#[tauri::command]
pub fn write_clipboard_text(text: String) -> Result<(), GuiError> {
    let mut clipboard = arboard::Clipboard::new().map_err(|error| {
        GuiError::coded(
            "gui.clipboard.open_failed",
            "gui.clipboard.openFailed",
            error.to_string(),
        )
    })?;
    clipboard.set_text(text).map_err(|error| {
        GuiError::coded(
            "gui.clipboard.write_failed",
            "gui.clipboard.writeFailed",
            error.to_string(),
        )
    })
}
