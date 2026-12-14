use crate::{CliContext, CliError};
use poem_i18n::t_with_params;
use std::path::{Component, Path, PathBuf};

pub const SESSION_WORKSPACE_TRUST_KEY: &str = "workspaceTrustAccepted";

/// 交互式工作区信任会由子级继承，与旧版客户端一致。
///
/// 持久化信任的唯一权威来源是 [`poem_config::workspace_trust`]，CLI 不再自行
/// 解析全局配置，避免与配置层（项目级 settings 的授权判定）产生判定漂移。
pub fn is_workspace_trusted(context: &CliContext) -> bool {
    if !context.interactive {
        return true;
    }
    if context
        .config
        .get(SESSION_WORKSPACE_TRUST_KEY)
        .is_some_and(|value| value == "true")
    {
        return true;
    }
    poem_config::workspace_trust::is_workspace_trusted(&context.workspace_root)
}

/// Persist trust for a project. Trusting the home directory remains session-only.
pub fn accept_workspace_trust(context: &mut CliContext) -> Result<(), CliError> {
    accept_workspace_trust_with_paths(
        context,
        &global_config_path(),
        poem_config::default_user_home_dir().as_deref(),
    )
}

fn accept_workspace_trust_with_paths(
    context: &mut CliContext,
    config_path: &Path,
    home: Option<&Path>,
) -> Result<(), CliError> {
    let workspace = absolute_normalized_path(&context.workspace_root)?;
    let is_home = home
        .and_then(|home| absolute_normalized_path(home).ok())
        .is_some_and(|home| paths_equal(&home, &workspace));
    if !is_home {
        poem_config::workspace_trust::trust_workspace_at(&workspace, config_path).map_err(
            |error| CliError::Config {
                reason: t_with_params(
                    "cli.workspaceTrust.persistFailed",
                    &[("error", &error.to_string())],
                ),
            },
        )?;
    }
    context
        .config
        .insert(SESSION_WORKSPACE_TRUST_KEY.to_string(), "true".to_string());
    Ok(())
}

#[cfg(test)]
pub(crate) fn accept_workspace_trust_at(
    context: &mut CliContext,
    config_path: &Path,
    home: Option<&Path>,
) -> Result<(), CliError> {
    accept_workspace_trust_with_paths(context, config_path, home)
}

pub fn global_config_path() -> PathBuf {
    poem_config::workspace_trust::global_config_path()
}

fn absolute_normalized_path(path: &Path) -> Result<PathBuf, CliError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.workspaceTrust.resolvePathFailed",
                    &[("error", &error.to_string())],
                ),
            })?
            .join(path)
    };
    Ok(normalize_lexically(&absolute))
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    config_keys_equal(
        &left.to_string_lossy().replace('\\', "/"),
        &right.to_string_lossy().replace('\\', "/"),
    )
}

fn config_keys_equal(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poem-workspace-trust-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn read_config(path: &Path) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn trust_is_persisted_without_overwriting_other_global_fields() {
        let root = temp_root("persist");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&config, r#"{"oauthAccount":{"id":"kept"}}"#).unwrap();
        let project = root.join("repo");
        poem_config::workspace_trust::trust_workspace_at(&project, &config).unwrap();

        let value = read_config(&config);
        assert_eq!(value["oauthAccount"]["id"], "kept");
        assert!(
            poem_config::workspace_trust::is_workspace_trusted_at(&project.join("child"), &config)
                .unwrap()
        );
        assert!(
            !poem_config::workspace_trust::is_workspace_trusted_at(&root.join("other"), &config)
                .unwrap()
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_global_config_fails_closed() {
        let root = temp_root("malformed");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&config, "not-json").unwrap();
        assert!(
            poem_config::workspace_trust::is_workspace_trusted_at(&root.join("repo"), &config)
                .is_err()
        );
        assert!(
            poem_config::workspace_trust::trust_workspace_at(&root.join("repo"), &config).is_err()
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn active_global_config_lock_fails_without_overwriting_config() {
        let root = temp_root("locked");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&config, r#"{"unknown":{"kept":true}}"#).unwrap();
        // 必须持有真实的 OS 文件锁；只写一个同名文件并不会阻止写入器。
        let lock_path = root.join(".poem.json.lock");
        let lock_file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        lock_file.try_lock().unwrap();

        let result = poem_config::workspace_trust::trust_workspace_at(&root.join("repo"), &config);

        assert!(result.is_err());
        let value = read_config(&config);
        assert_eq!(value["unknown"]["kept"], true);
        assert!(value.get("projects").is_none());
        drop(lock_file);
        let _ = fs::remove_dir_all(root);
    }
}
