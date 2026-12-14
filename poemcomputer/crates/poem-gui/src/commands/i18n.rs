//! Runtime GUI language resources.
//!
//! Locale JSON files are shipped as external Tauri resources so they do not
//! get embedded in the frontend JavaScript bundle.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use tauri::{AppHandle, Manager};

pub struct NativeLanguageUi {
    pub items: Vec<(tauri::menu::MenuItem<tauri::Wry>, &'static str)>,
}

/// Keep native menus and detached window titles in the same language as React.
#[tauri::command]
pub fn gui_set_locale(app: AppHandle, locale: String) -> Result<(), String> {
    let locale = poem_i18n::Locale::from_code(&locale)
        .ok_or_else(|| "i18n.resource.unsupported".to_string())?;
    poem_i18n::set_language(locale);
    let catalog = poem_i18n::I18nCatalog::builtin();
    if let Some(native) = app.try_state::<NativeLanguageUi>() {
        for (item, key) in &native.items {
            item.set_text(catalog.t(locale, key))
                .map_err(|error| error.to_string())?;
        }
    }
    for (name, window) in app.webview_windows() {
        if name.starts_with("detached-") {
            window
                .set_title(&catalog.t(locale, "ui.window.detachedTitle"))
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn locale_file_candidates(app: &AppHandle, locale: &str) -> Vec<PathBuf> {
    let file_name = format!("{locale}.json");
    let mut candidates = Vec::new();
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(
            resource_dir
                .join("resources")
                .join("language")
                .join(&file_name),
        );
        candidates.push(resource_dir.join("language").join(&file_name));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("language")
            .join(file_name),
    );
    candidates
}

#[tauri::command]
pub fn gui_load_locale(app: AppHandle, locale: String) -> Result<HashMap<String, String>, String> {
    let locale = match locale.as_str() {
        "zh-CN" | "en-US" => locale,
        _ => return Err(format!("Unsupported GUI locale: {locale}")),
    };

    for path in locale_file_candidates(&app, &locale) {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => continue,
        };
        // 返回类型是 HashMap，序列化后就是一个 JSON 对象；这里仍要保证结构合法，
        // 但用 `HashMap<String, String>` 直接反序列化，只解析一遍，不再经过
        // `serde_json::Value` 再逐项拷贝（800 KB 的文件原先要解析 + 遍历 + 分配两遍）。
        let dictionary: HashMap<String, String> = serde_json::from_str(&text)
            .map_err(|error| format!("Failed to parse GUI locale {locale}: {error}"))?;
        return Ok(dictionary);
    }

    Err(format!("GUI locale resource not found: {locale}.json"))
}
