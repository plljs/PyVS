//! Passive bindings for a single MCP server's on-disk configuration.
use poem_i18n::t;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Serialize, PartialEq, Eq)]
struct Projection {
    server: Option<String>,
    enable_all: Option<bool>,
    disabled: bool,
    /// 该文件 `mcpServerConsents` 中属于此服务器名的授权指纹；授权新增或撤销都会改变它。
    consents: Vec<String>,
    tokens: Vec<String>,
}
fn projection(root: &serde_json::Value, name: &str) -> Result<Projection, String> {
    if !root.is_object() {
        return Err(t("cli.mcpSettingsGuard.settingsNotObject"));
    }
    let server = match root.get("mcpServers") {
        None => None,
        Some(serde_json::Value::Object(servers)) => servers
            .get(name)
            .map(|value| {
                let config = poem_config::McpServerConfig::deserialize(value)
                    .map_err(|_| t("cli.mcpSettingsGuard.serverSettingsInvalid"))?;
                let bytes = serde_json::to_vec(&config)
                    .map_err(|_| t("cli.mcpSettingsGuard.bindFailed"))?;
                Ok::<_, String>(poem_plugins::install_receipt::digest(&bytes))
            })
            .transpose()?,
        Some(_) => return Err(t("cli.mcpSettingsGuard.mcpServersNotObject")),
    };
    let membership = |key: &str| -> Result<bool, String> {
        let Some(value) = root.get(key) else {
            return Ok(false);
        };
        let values = value
            .as_array()
            .ok_or_else(|| t("cli.mcpSettingsGuard.approvalNotStringArray"))?;
        if values.len() > 4096
            || values
                .iter()
                .any(|value| value.as_str().is_none_or(|name| name.len() > 2048))
        {
            return Err(t("cli.mcpSettingsGuard.approvalInvalid"));
        }
        Ok(values.iter().any(|value| value.as_str() == Some(name)))
    };
    let enable_all = root
        .get("enableAllProjectMcpServers")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| t("cli.mcpSettingsGuard.projectApprovalInvalid"))
        })
        .transpose()?;
    let mut consents: Vec<String> = match root.get("mcpServerConsents") {
        None => Vec::new(),
        Some(serde_json::Value::Object(map)) => map
            .iter()
            .filter(|(_, record)| record.get("name").and_then(|value| value.as_str()) == Some(name))
            .map(|(fingerprint, _)| fingerprint.clone())
            .collect(),
        Some(_) => return Err(t("cli.mcpSettingsGuard.consentsNotObject")),
    };
    consents.sort();
    Ok(Projection {
        server,
        enable_all,
        disabled: membership("disabledMcpjsonServers")?,
        consents,
        tokens: vec![],
    })
}
fn read(path: &Path, name: &str) -> Result<Projection, String> {
    let bytes = || -> Result<Vec<u8>, String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(b"{}".to_vec()),
            Err(_) => return Err(t("cli.mcpSettingsGuard.readFailed")),
        };
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| t("cli.mcpSettingsGuard.readFailed"))?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(t("cli.mcpSettingsGuard.readBudgetExceeded"));
        }
        Ok(bytes)
    };
    for _ in 0..3 {
        let revisions = poem_config::commands::read_activation_revision_snapshot(path)
            .map_err(|error| error.to_string())?;
        let first = bytes()?;
        let root: serde_json::Value =
            serde_json::from_slice(&first).map_err(|_| t("cli.mcpSettingsGuard.jsonInvalid"))?;
        let mut result = projection(&root, name)?;
        result.tokens = ["mcpServers", "disabledMcpjsonServers"]
            .iter()
            .map(|field| revisions.token(field, name))
            .chain(std::iter::once(
                revisions.token("enableAllProjectMcpServers", ""),
            ))
            .collect();
        if first == bytes()?
            && revisions
                == poem_config::commands::read_activation_revision_snapshot(path)
                    .map_err(|error| error.to_string())?
        {
            return Ok(result);
        }
    }
    Err(t("cli.mcpSettingsGuard.changedWhileAuthorizing"))
}
pub(super) struct SettingsGuard {
    name: String,
    files: Vec<(PathBuf, Projection)>,
}
impl SettingsGuard {
    pub(super) fn capture(context: &crate::CliContext, name: &str) -> Result<Self, String> {
        let mut paths: BTreeSet<_> = context
            .runtime_config
            .loaded_files
            .iter()
            .cloned()
            .collect();
        paths.extend(
            context
                .runtime_config
                .settings_sources
                .iter()
                .filter_map(|source| source.path.clone()),
        );
        for source in ["user", "project", "local"] {
            if let Ok(path) = crate::config::get_config_path_for_source(context, Some(source)) {
                paths.insert(path);
            }
        }
        if let Some(path) =
            poem_config::loader::discover_project_mcp_config(&context.workspace_root)
        {
            paths.insert(path);
        }
        paths.insert(context.workspace_root.join(".mcp.json"));
        paths.retain(|path| {
            !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        });
        if paths.len() > 64 {
            return Err(t("cli.mcpSettingsGuard.tooManyFiles"));
        }
        let mut files = Vec::new();
        for path in paths {
            let current = read(&path, name)?;
            for source in context
                .runtime_config
                .settings_sources
                .iter()
                .filter(|source| source.path.as_ref() == Some(&path))
            {
                let root = serde_json::to_value(&source.config)
                    .map_err(|_| t("cli.mcpSettingsGuard.bindLoadedFailed"))?;
                let mut loaded = projection(&root, name)?;
                loaded.tokens = current.tokens.clone();
                loaded.consents = current.consents.clone();
                if current != loaded {
                    return Err(t("cli.mcpSettingsGuard.changedSinceLoad"));
                }
            }
            files.push((path, current));
        }
        Ok(Self {
            name: name.into(),
            files,
        })
    }
    pub(super) fn check(&self) -> Result<(), String> {
        for (path, expected) in &self.files {
            if &read(path, &self.name)? != expected {
                return Err(t("cli.mcpSettingsGuard.changedReconnect"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unobserved_cooperative_server_and_approval_aba_revoke_cached_binding() {
        for field in [
            "mcpServers",
            "disabledMcpjsonServers",
            "enableAllProjectMcpServers",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            poem_config::commands::mutate_json_config_atomic(&path, |root| {
                root.insert(
                    "mcpServers".into(),
                    serde_json::json!({"docs":{"command":"node"}}),
                );
                Ok(())
            })
            .unwrap();
            let guard = SettingsGuard {
                name: "docs".into(),
                files: vec![(path.clone(), read(&path, "docs").unwrap())],
            };
            for restore in [false, true] {
                poem_config::commands::mutate_json_config_atomic(&path, |root| {
                    if field == "mcpServers" {
                        root[field]["docs"]["command"] =
                            serde_json::json!(if restore { "node" } else { "other" });
                    } else if restore {
                        root.remove(field);
                    } else {
                        root.insert(
                            field.into(),
                            if field == "enableAllProjectMcpServers" {
                                serde_json::json!(true)
                            } else {
                                serde_json::json!(["docs"])
                            },
                        );
                    }
                    Ok(())
                })
                .unwrap();
            }
            assert!(guard.check().is_err(), "{field}");
        }
    }
    #[test]
    fn consent_grant_and_revoke_for_the_server_invalidate_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let write = |value: serde_json::Value| {
            std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap()
        };
        write(serde_json::json!({"mcpServerConsents":{"aaa":{"name":"other"}}}));
        let guard = SettingsGuard {
            name: "docs".into(),
            files: vec![(path.clone(), read(&path, "docs").unwrap())],
        };
        write(
            serde_json::json!({"mcpServerConsents":{"aaa":{"name":"other"},"zzz":{"name":"other"}}}),
        );
        guard.check().unwrap();
        write(
            serde_json::json!({"mcpServerConsents":{"aaa":{"name":"other"},"bbb":{"name":"docs"}}}),
        );
        assert!(guard.check().is_err());
        let granted = SettingsGuard {
            name: "docs".into(),
            files: vec![(path.clone(), read(&path, "docs").unwrap())],
        };
        guard.check().unwrap_err();
        write(serde_json::json!({"mcpServerConsents":{"aaa":{"name":"other"}}}));
        assert!(granted.check().is_err());
    }
    #[test]
    fn server_projection_ignores_unrelated_changes_but_rejects_disable_and_overlay() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let write = |value: serde_json::Value| {
            std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap()
        };
        write(serde_json::json!({"mcpServers":{"docs":{"command":"node"}}}));
        let guard = SettingsGuard {
            name: "docs".into(),
            files: vec![(path.clone(), read(&path, "docs").unwrap())],
        };
        write(
            serde_json::json!({"appearance":"dark","mcpServers":{"docs":{"command":"node"},"other":{"disabled":true}}}),
        );
        guard.check().unwrap();
        write(serde_json::json!({"mcpServers":{"docs":{"command":"node","disabled":true}}}));
        assert!(guard.check().is_err());
        let absent = root.path().join("missing/settings.local.json");
        let overlay = SettingsGuard {
            name: "docs".into(),
            files: vec![(absent.clone(), read(&absent, "docs").unwrap())],
        };
        assert!(!absent.parent().unwrap().exists());
        std::fs::create_dir(absent.parent().unwrap()).unwrap();
        std::fs::write(absent, r#"{"disabledMcpjsonServers":["docs"]}"#).unwrap();
        assert!(overlay.check().is_err());
    }
}
