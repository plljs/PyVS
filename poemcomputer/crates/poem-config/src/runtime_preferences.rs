//! Shared, child-process-only execution preferences for GUI and CLI.
use serde_json::Value;
use std::path::Path;

pub fn validate(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or("runtimePreferences must be an object")?;
    for (key, value) in object {
        if key == "memos_llm_roles" {
            validate_memos_roles(value)?;
            continue;
        }
        if !matches!(
            key.as_str(),
            "powershellPath"
                | "bashPath"
                | "gitDirectory"
                | "temporaryDirectory"
                | "shellCacheDirectory"
                | "environment"
                | "wslDistribution"
                | "wslShell"
                | "cacheDirectory"
        ) {
            return Err(format!("unsupported runtime preference: {key}"));
        }
        let text = value
            .as_str()
            .ok_or_else(|| format!("{key} must be a string"))?
            .trim();
        if text.is_empty() {
            continue;
        }
        if key == "environment" {
            if !matches!(text, "native" | "wsl") {
                return Err("environment must be native or wsl".into());
            }
            if text == "wsl" && !cfg!(windows) {
                return Err("WSL requires Windows".into());
            }
            continue;
        }
        if key == "wslDistribution" {
            if text.starts_with('-') || text.chars().any(|c| c.is_control()) {
                return Err("invalid WSL distribution".into());
            }
            continue;
        }
        if key == "wslShell" {
            if !text.starts_with('/') || text.chars().any(|c| c.is_control()) {
                return Err("wslShell must be an absolute Linux path".into());
            }
            continue;
        }
        let path = Path::new(text);
        if !path.is_absolute() {
            return Err(format!("{key} must be an absolute path"));
        }
        if key.ends_with("Path") {
            if !path.is_file() {
                return Err(format!("{key}: executable does not exist"));
            }
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let names: &[&str] = if key == "powershellPath" {
                &["pwsh.exe", "powershell.exe", "pwsh"]
            } else {
                &["bash.exe", "bash", "sh"]
            };
            if !names.contains(&name.as_str()) {
                return Err(format!("{key}: unexpected executable name"));
            }
            if cfg!(windows) && key == "bashPath" {
                let normalized = path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let system_root = std::env::var("SystemRoot")
                    .unwrap_or_else(|_| "C:/Windows".into())
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if normalized.contains("/windowsapps/")
                    || normalized.starts_with(&format!("{system_root}/system32/"))
                {
                    return Err("bashPath: WSL/store aliases are not supported; select a native Git Bash executable".into());
                }
            }
        } else if !path.is_dir() {
            return Err(format!("{key}: directory does not exist"));
        }
        if key == "gitDirectory"
            && !path
                .join(if cfg!(windows) { "git.exe" } else { "git" })
                .is_file()
        {
            return Err("gitDirectory must contain the Git executable".into());
        }
    }
    Ok(())
}

/// Structured preferences are explicitly typed; execution paths remain strings.
pub fn validate_memos_roles(value: &Value) -> Result<(), String> {
    let roles = value
        .as_object()
        .ok_or("memos_llm_roles must be an object")?;
    for (role, model) in roles {
        if !matches!(role.as_str(), "dream" | "organize" | "parse" | "reason") {
            return Err(format!("unsupported MemOS role: {role}"));
        }
        let model = model.as_str().ok_or("MemOS role model must be a string")?;
        if model.len() > 512 || model.chars().any(char::is_control) {
            return Err("invalid MemOS role model name".into());
        }
    }
    Ok(())
}

pub fn child_environment(value: &Value) -> Result<Vec<(String, String)>, String> {
    validate(value)?;
    let mut env = Vec::new();
    for (key, variable) in [
        ("powershellPath", "POEM_EXEC_POWERSHELL"),
        ("bashPath", "POEM_EXEC_BASH"),
        ("environment", "POEM_EXEC_ENVIRONMENT"),
        ("wslDistribution", "POEM_WSL_DISTRO"),
        ("wslShell", "POEM_WSL_SHELL"),
    ] {
        if let Some(path) = value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            env.push((variable.into(), path.into()));
        }
    }
    if let Some(path) = value
        .get("temporaryDirectory")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        for variable in ["TEMP", "TMP", "TMPDIR"] {
            env.push((variable.into(), path.into()));
        }
    }
    if let Some(path) = value
        .get("gitDirectory")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let mut paths = vec![std::path::PathBuf::from(path)];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        env.push((
            "PATH".into(),
            std::env::join_paths(paths)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned(),
        ));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_relative_missing_and_unknown_preferences() {
        assert!(validate(&serde_json::json!({"bashPath":"relative/bash"})).is_err());
        assert!(validate(&serde_json::json!({"environment":"invalid"})).is_err());
        assert!(validate(&serde_json::json!({"powershellPath":false})).is_err());
        assert!(
            child_environment(&serde_json::json!({}))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn temporary_directory_is_child_only() {
        let before = std::env::var_os("TMPDIR");
        let prefs = serde_json::json!({"temporaryDirectory":std::env::temp_dir()});
        let values = child_environment(&prefs).unwrap();
        assert_eq!(values.len(), 3);
        assert_eq!(std::env::var_os("TMPDIR"), before);
    }
}
