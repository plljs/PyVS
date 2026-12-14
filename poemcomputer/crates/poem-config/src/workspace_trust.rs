//! 工作区信任（workspace trust）。
//!
//! 仓库内的项目级 settings（`.poem/settings.json` 等）可能来自任意克隆来源，
//! 因此只能**收紧**权限。只有用户显式信任过的工作区，才允许项目级 settings
//! 授予权限：`permissions.allow`、`additionalDirectories`、提权型
//! `permissionMode`，以及“自动批准项目 MCP server”。
//!
//! 信任状态持久化在用户级全局配置中，与 CLI/TUI 的信任对话框共用同一份数据：
//! `projects.<normalized-path>.hasTrustDialogAccepted = true`。

use crate::schema::ConfigError;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// 全局配置文件路径。
///
/// 默认是 `~/.poem.json`；设置 `POEM_CONFIG_DIR`/`CLAUDE_CONFIG_DIR` 时位于该目录下。
/// 若旧版 `<config-home>/.config.json` 存在则优先使用它，保持向后兼容。
pub fn global_config_path() -> PathBuf {
    let home = user_home_dir().unwrap_or_else(|| PathBuf::from("."));
    let config_home = std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".poem"));
    let legacy = config_home.join(".config.json");
    if legacy.is_file() {
        return legacy;
    }
    let base = std::env::var_os("POEM_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or(home);
    let suffix = if std::env::var_os("POEM_CODE_CUSTOM_OAUTH_URL").is_some() {
        "-custom-oauth"
    } else if env_truthy("USE_LOCAL_OAUTH") && env_is_ant() {
        "-local-oauth"
    } else if env_truthy("USE_STAGING_OAUTH") && env_is_ant() {
        "-staging-oauth"
    } else {
        ""
    };
    base.join(format!(".poem{suffix}.json"))
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn env_is_ant() -> bool {
    std::env::var("USER_TYPE").is_ok_and(|value| value == "ant")
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// 工作区是否已被用户显式信任。
///
/// 读取失败或配置损坏时按**未信任**处理（fail-closed）。
pub fn is_workspace_trusted(workspace: &Path) -> bool {
    is_workspace_trusted_at(workspace, &global_config_path()).unwrap_or(false)
}

/// 使用指定全局配置文件判断信任状态。
///
/// 信任会向父目录传播：信任仓库根目录后，其子目录同样被视为可信。
/// 但某个目录被显式“取消信任”（`trustRevoked`）后，它自己和它的子目录不再继承更上层的信任。
pub fn is_workspace_trusted_at(workspace: &Path, config_path: &Path) -> Result<bool, ConfigError> {
    Ok(workspace_trust_state_at(workspace, config_path)?.trusted)
}

/// 一个项目的信任状态及其来源，供界面区分“自己被信任”和“继承自父目录”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceTrustState {
    pub trusted: bool,
    /// 信任是否直接记录在这个目录上（而不是从父目录继承）。
    pub direct: bool,
    /// 继承时，提供信任的祖先目录（配置里的键）。
    pub inherited_from: Option<String>,
    /// 这个目录自己是否被显式取消过信任（因此不会继承父目录的信任）。
    pub revoked: bool,
}

/// 计算信任状态：自下而上找第一个有明确记录的目录，离工作区最近的记录优先。
pub fn workspace_trust_state_at(
    workspace: &Path,
    config_path: &Path,
) -> Result<WorkspaceTrustState, ConfigError> {
    let value = read_global_config(config_path)?;
    let untrusted = WorkspaceTrustState {
        trusted: false,
        direct: false,
        inherited_from: None,
        revoked: false,
    };
    let Some(projects) = value.get("projects").and_then(Value::as_object) else {
        return Ok(untrusted);
    };
    let flag =
        |entry: &Value, name: &str| entry.get(name).and_then(Value::as_bool).unwrap_or(false);
    let mut current = absolute_normalized_path(workspace);
    let mut first = true;
    loop {
        let key = path_config_key(&current);
        if let Some((_, entry)) = projects
            .iter()
            .find(|(candidate, _)| config_keys_equal(candidate, &key))
        {
            if flag(entry, "hasTrustDialogAccepted") {
                return Ok(WorkspaceTrustState {
                    trusted: true,
                    direct: first,
                    inherited_from: (!first).then(|| key.clone()),
                    revoked: false,
                });
            }
            if flag(entry, "trustRevoked") {
                return Ok(WorkspaceTrustState {
                    revoked: first,
                    ..untrusted
                });
            }
        }
        let Some(parent) = current.parent() else {
            return Ok(untrusted);
        };
        if parent == current {
            return Ok(untrusted);
        }
        current = parent.to_path_buf();
        first = false;
    }
}

/// 持久化信任到全局配置。
pub fn trust_workspace(workspace: &Path) -> Result<(), ConfigError> {
    trust_workspace_at(workspace, &global_config_path())
}

/// 使用指定全局配置文件持久化信任。
pub fn trust_workspace_at(workspace: &Path, config_path: &Path) -> Result<(), ConfigError> {
    let key = path_config_key(&absolute_normalized_path(workspace));
    crate::commands::mutate_json_config_atomic(config_path, |root| {
        let projects = root
            .entry("projects")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: "projects".to_string(),
                reason: "global config projects must be a JSON object".to_string(),
            })?;
        let existing_key = projects
            .keys()
            .find(|candidate| config_keys_equal(candidate, &key))
            .cloned()
            .unwrap_or_else(|| key.clone());
        let project = projects
            .entry(existing_key)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: format!("projects.{key}"),
                reason: "global config project entry must be a JSON object".to_string(),
            })?;
        project.insert("hasTrustDialogAccepted".to_string(), Value::Bool(true));
        project.remove("trustRevoked");
        Ok(())
    })
}

/// 取消对某个目录的信任（只动这一个目录的记录，不影响兄弟目录）。
///
/// 同时写入 `trustRevoked`，这样即使父目录仍被信任，这个目录也不会再继承它。
/// 目录本来就没有记录时也会写入，用来挡住继承。
pub fn untrust_workspace(workspace: &Path) -> Result<(), ConfigError> {
    untrust_workspace_at(workspace, &global_config_path())
}

/// 使用指定全局配置文件取消信任。
pub fn untrust_workspace_at(workspace: &Path, config_path: &Path) -> Result<(), ConfigError> {
    let key = path_config_key(&absolute_normalized_path(workspace));
    crate::commands::mutate_json_config_atomic(config_path, |root| {
        let projects = root
            .entry("projects")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: "projects".to_string(),
                reason: "global config projects must be a JSON object".to_string(),
            })?;
        let existing_key = projects
            .keys()
            .find(|candidate| config_keys_equal(candidate, &key))
            .cloned()
            .unwrap_or_else(|| key.clone());
        let project = projects
            .entry(existing_key)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: format!("projects.{key}"),
                reason: "global config project entry must be a JSON object".to_string(),
            })?;
        project.insert("hasTrustDialogAccepted".to_string(), Value::Bool(false));
        project.insert("trustRevoked".to_string(), Value::Bool(true));
        Ok(())
    })
}

fn read_global_config(path: &Path) -> Result<Value, ConfigError> {
    match fs::read_to_string(path) {
        Ok(source) => serde_json::from_str(&source).map_err(|error| ConfigError::InvalidField {
            field: "global-config".to_string(),
            reason: format!("cannot parse global config {}: {error}", path.display()),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(error) => Err(ConfigError::Io {
            path: path.to_path_buf(),
            reason: error.to_string(),
        }),
    }
}

fn absolute_normalized_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    normalize_lexically(&absolute)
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

fn path_config_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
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

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poem-config-trust-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn trust_propagates_to_children_and_preserves_other_fields() {
        let root = temp_root("persist");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&config, r#"{"oauthAccount":{"id":"kept"}}"#).unwrap();
        let project = root.join("repo");
        trust_workspace_at(&project, &config).unwrap();

        let value = read_global_config(&config).unwrap();
        assert_eq!(value["oauthAccount"]["id"], "kept");
        assert!(is_workspace_trusted_at(&project.join("child"), &config).unwrap());
        assert!(!is_workspace_trusted_at(&root.join("other"), &config).unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn untrust_is_per_project_and_blocks_inheritance_from_a_trusted_parent() {
        let root = temp_root("untrust");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        let parent = root.join("mono");
        let a = parent.join("a");
        let b = parent.join("b");
        trust_workspace_at(&parent, &config).unwrap();
        // 子项目继承父目录的信任，并能看出来源。
        let state = workspace_trust_state_at(&a, &config).unwrap();
        assert!(state.trusted && !state.direct && state.inherited_from.is_some());
        assert!(workspace_trust_state_at(&parent, &config).unwrap().direct);
        // 只取消 a：a 不再可信，b 和父目录不受影响。
        untrust_workspace_at(&a, &config).unwrap();
        assert!(!is_workspace_trusted_at(&a, &config).unwrap());
        assert!(!is_workspace_trusted_at(&a.join("deep"), &config).unwrap());
        assert!(workspace_trust_state_at(&a, &config).unwrap().revoked);
        assert!(is_workspace_trusted_at(&b, &config).unwrap());
        assert!(is_workspace_trusted_at(&parent, &config).unwrap());
        // 重新信任 a 会清掉取消标记。
        trust_workspace_at(&a, &config).unwrap();
        let state = workspace_trust_state_at(&a, &config).unwrap();
        assert!(state.trusted && state.direct && !state.revoked);
        // 取消父目录：没有自己记录的 b 随之失效，但已单独信任的 a 仍然可信。
        untrust_workspace_at(&parent, &config).unwrap();
        assert!(!is_workspace_trusted_at(&b, &config).unwrap());
        assert!(is_workspace_trusted_at(&a, &config).unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn untrusting_a_directly_trusted_project_without_parent_works() {
        let root = temp_root("untrust-direct");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        let project = root.join("repo");
        trust_workspace_at(&project, &config).unwrap();
        untrust_workspace_at(&project, &config).unwrap();
        assert!(!is_workspace_trusted_at(&project, &config).unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_config_means_untrusted() {
        let root = temp_root("missing");
        let config = root.join(".poem.json");
        assert!(!is_workspace_trusted_at(&root.join("repo"), &config).unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_config_fails_closed() {
        let root = temp_root("malformed");
        let config = root.join(".poem.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&config, "not-json").unwrap();
        assert!(is_workspace_trusted_at(&root.join("repo"), &config).is_err());
        assert!(trust_workspace_at(&root.join("repo"), &config).is_err());
        let _ = fs::remove_dir_all(root);
    }
}
