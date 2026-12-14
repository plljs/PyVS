//! Immutable source bindings for cached MCP leases. No controller/context cycle.
use poem_i18n::t;
use poem_plugins::install_receipt::Receipt;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[path = "plugin_enable_guard.rs"]
mod enable_guard;
#[path = "mcp_settings_guard.rs"]
mod settings_guard;
pub(crate) struct SourceGuard {
    bindings: Vec<(PathBuf, Receipt)>,
    roots: Vec<PathBuf>,
    stores: Vec<PathBuf>,
    policy_path: PathBuf,
    invalidated: AtomicBool,
    enabled: Option<enable_guard::EnableGuard>,
    settings: Option<settings_guard::SettingsGuard>,
}
impl SourceGuard {
    pub fn check(&self) -> Result<(), String> {
        if self.invalidated.load(Ordering::Acquire) {
            return Err(t("cli.mcpSourceGuard.leaseInvalidated"));
        }
        let result = (|| {
            for store in &self.stores {
                if crate::plugin::plugin_store_recovery_pending(store) {
                    return Err(t("cli.mcpSourceGuard.storeUnfinishedTransaction"));
                }
            }
            if let Some(settings) = &self.settings {
                settings.check()?;
            }
            if let Some(enabled) = &self.enabled {
                enabled.check()?;
            }
            for root in &self.roots {
                if !root.is_dir()
                    || root
                        .canonicalize()
                        .map_err(|_| t("cli.mcpSourceGuard.sourceDirectoryDisappeared"))?
                        != *root
                {
                    return Err(t("cli.mcpSourceGuard.sourceDirectoryRedirected"));
                }
            }
            if !self.bindings.is_empty() {
                let policy = poem_plugins::source_policy::snapshot(&self.policy_path)?.policy;
                for (root, expected) in &self.bindings {
                    let current = poem_plugins::install_receipt::read(root)?
                        .ok_or_else(|| t("cli.mcpSourceGuard.receiptDisappeared"))?;
                    if &current != expected {
                        return Err(t("cli.mcpSourceGuard.receiptChanged"));
                    }
                    current.source.check(&policy)?;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.invalidated.store(true, Ordering::Release);
        }
        result
    }
}
pub(crate) fn capture(
    context: &crate::CliContext,
    name: &str,
) -> Result<Option<Arc<SourceGuard>>, String> {
    capture_inner(context, name, false)
}
pub(crate) fn capture_connection(
    context: &crate::CliContext,
    name: &str,
) -> Result<Option<Arc<SourceGuard>>, String> {
    capture_inner(context, name, true)
}
fn capture_inner(
    context: &crate::CliContext,
    name: &str,
    bind_settings: bool,
) -> Result<Option<Arc<SourceGuard>>, String> {
    let settings = if bind_settings {
        Some(settings_guard::SettingsGuard::capture(context, name)?)
    } else {
        None
    };
    if !name.starts_with("plugin:") {
        return Ok(settings.map(|settings| {
            Arc::new(SourceGuard {
                bindings: vec![],
                roots: vec![],
                stores: vec![],
                policy_path: poem_plugins::source_policy::default_path(),
                invalidated: AtomicBool::new(false),
                enabled: None,
                settings: Some(settings),
            })
        }));
    }
    let plugins =
        crate::runtime::discover_plugins_for_runtime(context).map_err(|e| e.to_string())?;
    let mut matches = plugins.iter().filter(|plugin| {
        name.starts_with(&format!(
            "plugin:{}:",
            crate::runtime::plugin_source_id_for_runtime(&plugin.root_dir, &plugin.manifest.id)
        ))
    });
    let Some(root) = matches.next() else {
        return Err(t("cli.mcpSourceGuard.sourceNotInstalled"));
    };
    if matches.next().is_some() {
        return Err(t("cli.mcpSourceGuard.ambiguousSource"));
    }
    crate::runtime::validate_plugin_activation(context, &plugins, &root.manifest.id)
        .map_err(|e| e.to_string())?;
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    let mut bindings = vec![];
    let mut roots = vec![];
    let mut enable_keys = BTreeSet::new();
    while let Some(plugin) = pending.pop() {
        if !seen.insert(plugin.manifest.id.clone()) {
            continue;
        }
        if seen.len() > 64 {
            return Err(t("cli.mcpSourceGuard.dependencyBindingLimit"));
        }
        let source_id =
            crate::runtime::plugin_source_id_for_runtime(&plugin.root_dir, &plugin.manifest.id);
        if !context
            .runtime_config
            .project
            .enabled_plugins
            .iter()
            .any(|id| id == &plugin.manifest.id || id == &source_id)
        {
            return Err(t("cli.mcpSourceGuard.disabledInSession"));
        }
        enable_keys.insert(plugin.manifest.id.clone());
        enable_keys.insert(source_id);
        roots.push(
            plugin
                .root_dir
                .canonicalize()
                .map_err(|_| t("cli.mcpSourceGuard.sourceDirectoryDisappeared"))?,
        );
        if crate::plugin::host_receipt_root(context, plugin).map_err(|e| e.to_string())? {
            if let Some(receipt) = poem_plugins::install_receipt::read(&plugin.root_dir)? {
                bindings.push((plugin.root_dir.clone(), receipt));
            }
        }
        for dependency in plugin
            .manifest
            .dependency_refs
            .iter()
            .chain(plugin.manifest.dependencies.keys())
        {
            let provider = plugins
                .iter()
                .find(|candidate| {
                    poem_plugins::dependency_graph::matches_id(&candidate.manifest.id, dependency)
                })
                .ok_or_else(|| t("cli.mcpSourceGuard.dependencyDisappeared"))?;
            pending.push(provider);
        }
    }
    let enabled = enable_guard::EnableGuard::capture(context, enable_keys)?;
    let mut stores = BTreeSet::from([crate::runtime::plugin_directory_for_runtime(context)]);
    for root in &roots {
        if let Some(parent) = root.parent() {
            stores.insert(parent.to_path_buf());
        }
    }
    let guard = Arc::new(SourceGuard {
        bindings,
        roots,
        stores: stores.into_iter().collect(),
        policy_path: poem_plugins::source_policy::default_path(),
        invalidated: AtomicBool::new(false),
        enabled: Some(enabled),
        settings,
    });
    guard.check()?;
    Ok(Some(guard))
}
#[cfg(test)]
pub(super) fn fixture(root: PathBuf, receipt: Receipt, policy_path: PathBuf) -> Arc<SourceGuard> {
    Arc::new(SourceGuard {
        stores: root
            .parent()
            .map(|p| vec![p.to_path_buf()])
            .unwrap_or_default(),
        roots: vec![root.canonicalize().unwrap()],
        bindings: vec![(root, receipt)],
        policy_path,
        invalidated: AtomicBool::new(false),
        enabled: None,
        settings: None,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_store_transaction_invalidates_cached_lease_permanently() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("plugin");
        std::fs::create_dir(&root).unwrap();
        let receipt = Receipt {
            version: 1,
            plugin_id: "fixture".into(),
            plugin_version: "1.0.0".into(),
            content_sha256: "a".repeat(64),
            source: poem_plugins::install_receipt::Source::LocalArchive {
                archive_sha256: "b".repeat(64),
            },
        };
        std::fs::write(
            root.join(poem_plugins::install_receipt::FILE_NAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let guard = fixture(root, receipt, temp.path().join("policy.json"));
        guard.check().unwrap();
        let transactions = temp.path().join(".transactions");
        std::fs::create_dir(&transactions).unwrap();
        let journal = transactions.join("group-fixture.json");
        std::fs::write(&journal, b"{}").unwrap();
        assert!(
            guard
                .check()
                .unwrap_err()
                .contains("unfinished transaction")
        );
        std::fs::remove_file(journal).unwrap();
        assert!(guard.check().unwrap_err().contains("invalidated"));
    }
    #[test]
    fn removed_source_directory_invalidates_lease_permanently() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("plugin");
        std::fs::create_dir(&root).unwrap();
        let receipt = Receipt {
            version: 1,
            plugin_id: "fixture".into(),
            plugin_version: "1.0.0".into(),
            content_sha256: "a".repeat(64),
            source: poem_plugins::install_receipt::Source::LocalArchive {
                archive_sha256: "b".repeat(64),
            },
        };
        std::fs::write(
            root.join(poem_plugins::install_receipt::FILE_NAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let guard = fixture(root.clone(), receipt, temp.path().join("policy.json"));
        guard.check().unwrap();
        let moved = temp.path().join("removed-plugin");
        std::fs::rename(&root, &moved).unwrap();
        assert!(guard.check().is_err());
        std::fs::rename(moved, root).unwrap();
        assert!(guard.check().is_err());
    }
    #[test]
    fn invalidated_source_does_not_revive_when_policy_is_relaxed() {
        let dir = tempfile::tempdir().unwrap();
        let receipt = Receipt {
            version: 1,
            plugin_id: "fixture".into(),
            plugin_version: "1.0.0".into(),
            content_sha256: "a".repeat(64),
            source: poem_plugins::install_receipt::Source::LocalArchive {
                archive_sha256: "b".repeat(64),
            },
        };
        std::fs::write(
            dir.path().join(poem_plugins::install_receipt::FILE_NAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let policy_path = dir.path().join("policy.json");
        let guard = fixture(dir.path().into(), receipt, policy_path.clone());
        guard.check().unwrap();
        let mut state = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
        state.policy.revoked_packages.insert("b".repeat(64));
        let state = poem_plugins::source_policy::save(&policy_path, &state.revision, &state.policy)
            .unwrap();
        assert!(guard.check().is_err());
        poem_plugins::source_policy::save(&policy_path, &state.revision, &Default::default())
            .unwrap();
        assert!(guard.check().is_err());
    }
}
