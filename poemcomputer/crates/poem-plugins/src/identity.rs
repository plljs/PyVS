//! Shared workspace identity for plugin grants, storage and durable tasks.
use std::path::{Component, Path, PathBuf};

pub fn workspace_key(workspace: &Path) -> Result<String, String> {
    let absolute = std::path::absolute(workspace).map_err(|error| error.to_string())?;
    let mut anchor = absolute.clone();
    let mut suffix = Vec::new();
    let mut resolved = loop {
        match std::fs::canonicalize(&anchor) {
            Ok(path) => break path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                suffix.push(
                    anchor
                        .file_name()
                        .ok_or("Invalid workspace identity")?
                        .to_owned(),
                );
                anchor = anchor
                    .parent()
                    .ok_or("Invalid workspace identity")?
                    .to_owned();
            }
            Err(error) => return Err(format!("Cannot resolve plugin workspace identity: {error}")),
        }
    };
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    let mut normalized = PathBuf::new();
    for part in resolved.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err("Invalid workspace identity".into());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let key = normalized.to_string_lossy().into_owned();
    // Preserve the existing durable-task principal convention on Windows.
    Ok(if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    })
}

pub fn principal(workspace: &Path, plugin_id: &str) -> Result<String, String> {
    Ok(format!("{}\0{}", workspace_key(workspace)?, plugin_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_workspace_principal_preserves_the_durable_task_namespace() {
        let root = tempfile::tempdir().unwrap();
        let previous = root.path().canonicalize().unwrap().display().to_string();
        let previous = if cfg!(windows) {
            previous.to_lowercase()
        } else {
            previous
        };
        assert_eq!(
            principal(root.path(), "plugin").unwrap(),
            format!("{previous}\0plugin")
        );
    }
    #[test]
    fn aliases_and_missing_descendants_use_one_identity_without_creating_directories() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("work")).unwrap();
        let work = root.path().join("work");
        assert_eq!(
            workspace_key(&work).unwrap(),
            workspace_key(&work.join("../work")).unwrap()
        );
        assert_eq!(
            workspace_key(&work.join("absent")).unwrap(),
            workspace_key(&work.join("./absent")).unwrap()
        );
        assert!(!work.join("absent").exists());
        if cfg!(windows) {
            assert_eq!(
                workspace_key(&work).unwrap(),
                workspace_key(Path::new(&work.display().to_string().to_uppercase())).unwrap()
            );
        }
    }
}
