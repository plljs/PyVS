use std::path::Path;
use tauri_plugin_shell::ShellExt;

fn vscode_uri(path: &str) -> Result<url::Url, String> {
    let normalized = path.replace('\\', "/");
    let normalized = normalized
        .strip_prefix("//?/UNC/")
        .map(|rest| format!("//{rest}"))
        .unwrap_or_else(|| {
            normalized
                .strip_prefix("//?/")
                .unwrap_or(&normalized)
                .to_owned()
        });
    let mut uri = url::Url::parse("vscode://file/").map_err(|e| e.to_string())?;
    uri.set_path(&format!("/{}", normalized.replace('%', "%25")));
    Ok(uri)
}

#[tauri::command]
pub fn open_changed_file(
    app: tauri::AppHandle,
    path: String,
    action: String,
) -> Result<(), String> {
    let file = Path::new(&path);
    if !file.is_absolute() || !file.is_file() {
        return Err(poem_i18n::t("gui.text.fc5219eccf68").into());
    }
    match action.as_str() {
        "vscode" => {
            let uri = vscode_uri(&path)?;
            #[allow(deprecated)]
            app.shell()
                .open(uri.as_str(), None)
                .map_err(|e| e.to_string())
        }
        "reveal" => {
            #[cfg(windows)]
            {
                std::process::Command::new("explorer.exe")
                    .arg(format!(
                        "/select,{}",
                        file.to_string_lossy().replace('/', "\\")
                    ))
                    .spawn()
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
            #[cfg(not(windows))]
            {
                #[allow(deprecated)]
                app.shell()
                    .open(
                        file.parent()
                            .ok_or(poem_i18n::t("gui.text.e94d291bc991"))?
                            .to_string_lossy(),
                        None,
                    )
                    .map_err(|e| e.to_string())
            }
        }
        _ => Err(poem_i18n::t("gui.text.c52ba7cdf580").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vscode_paths_are_encoded_and_preserve_network_paths() {
        let uri = vscode_uri(r"D:\项目\a #1.py").unwrap();
        assert_eq!(uri.scheme(), "vscode");
        assert_eq!(uri.host_str(), Some("file"));
        assert!(uri.as_str().ends_with("/a%20%231.py"));
        assert!(uri.fragment().is_none());
        assert_eq!(
            vscode_uri(r"D:\repo\literal%20.py").unwrap().path(),
            "/D:/repo/literal%2520.py"
        );
        assert_eq!(
            vscode_uri(r"\\?\D:\repo\a.py").unwrap().path(),
            "/D:/repo/a.py"
        );
        assert_eq!(
            vscode_uri(r"\\?\UNC\host\share\a.py").unwrap().path(),
            "///host/share/a.py"
        );
    }
}

#[derive(serde::Serialize)]
pub struct FilePreview {
    path: String,
    kind: String,
    content: String,
    revision: String,
}
fn resolve_preview_path(path: &str, workspace: &Path) -> Result<std::path::PathBuf, String> {
    resolve_preview_path_inner(path, workspace, true)
}
fn resolve_preview_path_inner(
    path: &str,
    workspace: &Path,
    decode: bool,
) -> Result<std::path::PathBuf, String> {
    let text = path.trim();
    let file = if text.starts_with("file:") {
        url::Url::parse(text)
            .map_err(|e| e.to_string())?
            .to_file_path()
            .map_err(|_| poem_i18n::t("gui.text.2c5f9aadfe79"))?
    } else {
        let value = std::path::PathBuf::from(text);
        if value.is_absolute() {
            value
        } else {
            workspace.join(value)
        }
    };
    let mut file = file;
    if !file.is_file() {
        for _ in 0..2 {
            let text = file.to_string_lossy();
            if let Some((base, line)) = text.rsplit_once(':') {
                if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) {
                    file = base.into();
                    continue;
                }
            }
            break;
        }
    }
    if !file.is_file() && decode && text.contains('%') {
        let mut bytes = Vec::new();
        let input = text.as_bytes();
        let mut index = 0;
        while index < input.len() {
            if input[index] == b'%' && index + 2 < input.len() {
                if let (Some(high), Some(low)) = (
                    (input[index + 1] as char).to_digit(16),
                    (input[index + 2] as char).to_digit(16),
                ) {
                    bytes.push((high * 16 + low) as u8);
                    index += 3;
                    continue;
                }
            }
            bytes.push(input[index]);
            index += 1;
        }
        if let Ok(decoded) = String::from_utf8(bytes) {
            if decoded != text {
                return resolve_preview_path_inner(&decoded, workspace, false);
            }
        }
    }
    if !file.is_file() {
        if let Some((base, _)) = text.split_once('#') {
            if !base.is_empty() {
                return resolve_preview_path_inner(base, workspace, false);
            }
        }
    }
    if !file.is_file() {
        return Err(poem_i18n::t_with_params(
            "gui.text.cef4dd39fa00",
            &[("p0", &format!("{}", file.display()))],
        ));
    }
    let file = file.canonicalize().map_err(|e| e.to_string())?;
    // 预览/保存只允许访问会话工作区内的文件。前端渲染的是模型可控内容，
    // 若不限制，一次注入即可读写任意本地文件（如 ~/.ssh/id_rsa、shell 配置）。
    // 工作区无法规范化(不存在等)时必须失败,不能放行。
    let root = workspace.canonicalize().map_err(|e| {
        format!(
            "Cannot verify the session workspace ({}): {e}",
            workspace.display()
        )
    })?;
    if !file.starts_with(&root) {
        return Err(format!(
            "Refusing to access a path outside the session workspace: {}",
            file.display()
        ));
    }
    Ok(file)
}
fn preview_workspace(
    state: &crate::GuiState,
    session_id: &str,
) -> Result<std::path::PathBuf, String> {
    let session = state
        .runtime
        .session_handler
        .get_session(session_id)
        .ok_or(poem_i18n::t("gui.text.2d98325ea8eb"))?;
    Ok(session
        .working_directory
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            crate::commands::config::load_config_internal()
                .working_directory
                .into()
        }))
}
fn read_preview(file: &Path) -> Result<FilePreview, String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .map_err(|e| e.to_string())?
        .take(20 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err(poem_i18n::t("gui.text.e02824e4870c").into());
    }
    let revision = format!("{:x}", Sha256::digest(&bytes));
    let extension = file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "pdf" => {
            if !bytes.starts_with(b"%PDF-") {
                return Err("Invalid PDF file header".into());
            }
            Some("application/pdf")
        }
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    };
    let (kind, content) = if let Some(mime) = mime {
        (
            if mime == "application/pdf" {
                "pdf"
            } else {
                "image"
            },
            format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            ),
        )
    } else {
        if bytes.contains(&0) {
            return Err(poem_i18n::t("gui.text.5952b167468a").into());
        }
        let text = String::from_utf8(bytes).map_err(|_| poem_i18n::t("gui.text.8f6a337d16ab"))?;
        (
            if matches!(extension.as_str(), "md" | "markdown") {
                "markdown"
            } else if matches!(extension.as_str(), "html" | "htm") {
                "html"
            } else {
                "code"
            },
            text,
        )
    };
    Ok(FilePreview {
        path: file.to_string_lossy().into_owned(),
        kind: kind.into(),
        content,
        revision,
    })
}
pub(super) fn read_plugin_document(path: &Path) -> Result<FilePreview, String> {
    read_preview(path)
}
#[tauri::command]
pub fn read_workspace_file(
    path: String,
    session_id: String,
    state: tauri::State<'_, crate::GuiState>,
) -> Result<FilePreview, String> {
    read_preview(&resolve_preview_path(
        &path,
        &preview_workspace(&state, &session_id)?,
    )?)
}
#[tauri::command]
pub fn save_workspace_file(
    path: String,
    session_id: String,
    content: String,
    revision: String,
    state: tauri::State<'_, crate::GuiState>,
) -> Result<FilePreview, String> {
    let file = resolve_preview_path(&path, &preview_workspace(&state, &session_id)?)?;
    write_preview(&file, &content, &revision)
}
fn write_preview(file: &Path, content: &str, revision: &str) -> Result<FilePreview, String> {
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        return Err("PDF previews are read-only".into());
    }
    use std::io::Write;
    let current = read_preview(file)?;
    if current.kind == "image" {
        return Err(poem_i18n::t("gui.text.619c4d069b6a").into());
    }
    if current.revision != revision {
        return Err(poem_i18n::t("gui.text.553e60851ba4").into());
    }
    if content.len() > 20 * 1024 * 1024 {
        return Err(poem_i18n::t("gui.text.c6304c3e53c4").into());
    }
    let temporary = file.with_file_name(format!(
        ".poem-editor-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos()
    ));
    let result = (|| {
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        output
            .write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        std::fs::set_permissions(
            &temporary,
            std::fs::metadata(file)
                .map_err(|e| e.to_string())?
                .permissions(),
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, file).map_err(|e| e.to_string())?;
        read_preview(file)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
#[tauri::command]
pub fn open_web_link(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(poem_i18n::t("gui.text.09b686f7b076").into());
    }
    #[allow(deprecated)]
    app.shell()
        .open(parsed.as_str(), None)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    #[test]
    fn pdf_preview_is_bounded_and_readonly() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("report.pdf");
        std::fs::write(&file, b"%PDF-1.4\n%test").unwrap();
        let preview = read_preview(&file).unwrap();
        assert_eq!(preview.kind, "pdf");
        assert!(preview.content.starts_with("data:application/pdf;base64,"));
        assert!(write_preview(&file, "overwrite", &preview.revision).is_err());
        std::fs::write(&file, b"not a PDF").unwrap();
        assert!(read_preview(&file).is_err());
    }
    #[test]
    fn preview_resolves_relative_unicode_file_and_preserves_text_and_revision() {
        let root = std::env::temp_dir().join(format!("poem-preview-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("登录.py");
        std::fs::write(&path, "print('你好')\r\n").unwrap();
        let resolved = resolve_preview_path("登录.py:12", &root).unwrap();
        let preview = read_preview(&resolved).unwrap();
        assert_eq!(preview.kind, "code");
        assert_eq!(preview.content, "print('你好')\r\n");
        assert_eq!(preview.revision.len(), 64);
        let updated = write_preview(&resolved, "print('updated')\n", &preview.revision).unwrap();
        assert_eq!(updated.content, "print('updated')\n");
        assert!(write_preview(&resolved, "stale overwrite", &preview.revision).is_err());
        assert_eq!(
            std::fs::read_to_string(&resolved).unwrap(),
            "print('updated')\n"
        );
        std::fs::write(root.join("space name.md"), "# preview").unwrap();
        assert_eq!(
            resolve_preview_path("space%20name.md#section", &root).unwrap(),
            root.join("space name.md").canonicalize().unwrap()
        );
        assert!(resolve_preview_path("missing.py", &root).is_err());
        std::fs::write(root.join("readme.md"), "# 标题").unwrap();
        assert_eq!(
            read_preview(&root.join("readme.md")).unwrap().kind,
            "markdown"
        );
        std::fs::write(root.join("test.png"), [137, 80, 78, 71]).unwrap();
        assert!(
            read_preview(&root.join("test.png"))
                .unwrap()
                .content
                .starts_with("data:image/png;base64,")
        );
        std::fs::write(root.join("binary.bin"), [0, 1, 2]).unwrap();
        assert!(read_preview(&root.join("binary.bin")).is_err());
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn workspace_unverifiable_rejects_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("secret.txt");
        std::fs::write(&file, "data").unwrap();
        let missing_workspace = root.path().join("no-such-workspace");
        assert!(resolve_preview_path(file.to_str().unwrap(), &missing_workspace).is_err());
    }
}
