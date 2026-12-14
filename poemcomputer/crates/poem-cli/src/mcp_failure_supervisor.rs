//! Demand-driven, durable host failure circuit. Never starts or replays work.
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    failures: u32,
    retry_at_ms: u64,
    isolated: bool,
    epoch: String,
}
impl Default for Entry {
    fn default() -> Self {
        Self {
            failures: 0,
            retry_at_ms: 0,
            isolated: false,
            epoch: "initial".into(),
        }
    }
}
fn initial_epoch() -> String {
    "initial".into()
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DurableState {
    version: u32,
    #[serde(default = "initial_epoch")]
    floor: String,
    entries: BTreeMap<String, Entry>,
}
#[derive(Default)]
pub(super) struct FailureSupervisor {
    entries: BTreeMap<String, Entry>,
    bindings: BTreeMap<String, (String, String)>,
    location: Option<(PathBuf, String)>,
    persistence_error: Option<String>,
    host_errors: BTreeMap<String, String>,
}
fn read_state(path: &Path) -> Result<DurableState, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            return Err(t("cli.mcpFailureSupervisor.unsafeMetadataFile"));
        }
        Ok(meta) if meta.len() > MAX_BYTES => {
            return Err(t("cli.mcpFailureSupervisor.metadataTooLarge"));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DurableState {
                version: 1,
                floor: initial_epoch(),
                entries: BTreeMap::new(),
            });
        }
        Err(error) => return Err(error.to_string()),
        _ => {}
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(t("cli.mcpFailureSupervisor.metadataTooLarge"));
    }
    let state: DurableState = serde_json::from_slice(&bytes)
        .map_err(|_| t("cli.mcpFailureSupervisor.metadataInvalidRepair"))?;
    if state.version != 1
        || (state.floor != "initial" && uuid::Uuid::parse_str(&state.floor).is_err())
        || state.entries.len() > MAX_ENTRIES
        || state.entries.iter().any(|(key, entry)| {
            key.len() != 64
                || !key.bytes().all(|ch| ch.is_ascii_hexdigit())
                || entry.failures > 5
                || entry.isolated != (entry.failures >= 5)
                || (entry.epoch != "initial" && uuid::Uuid::parse_str(&entry.epoch).is_err())
        })
    {
        return Err(t("cli.mcpFailureSupervisor.metadataSchemaInvalid"));
    }
    Ok(state)
}
impl FailureSupervisor {
    pub fn matches_scope(&self, root: &Path, workspace: &Path) -> Result<bool, String> {
        let scope = poem_plugins::identity::workspace_key(workspace)?;
        Ok(self
            .location
            .as_ref()
            .is_some_and(|(current_root, current_scope)| {
                current_root == root && current_scope == &scope
            }))
    }
    pub fn configure(&mut self, root: PathBuf, workspace: &Path) -> Result<(), String> {
        let scope = poem_plugins::identity::workspace_key(workspace)?;
        if self
            .location
            .as_ref()
            .is_none_or(|current| current != &(root.clone(), scope.clone()))
        {
            self.location = Some((root, scope));
            self.entries.clear();
            self.bindings.clear();
            self.persistence_error = None;
            self.host_errors.clear();
        }
        Ok(())
    }
    fn key(&self, name: &str, fingerprint: &str) -> String {
        digest(&format!(
            "{}\0{name}\0{fingerprint}",
            self.location
                .as_ref()
                .map(|(_, scope)| scope.as_str())
                .unwrap_or("memory")
        ))
    }
    fn transaction<T>(
        &self,
        write: bool,
        operation: impl FnOnce(&mut DurableState) -> Result<T, String>,
    ) -> Result<T, String> {
        let (root, _) = self
            .location
            .as_ref()
            .ok_or_else(|| t("cli.mcpFailureSupervisor.persistenceNotConfigured"))?;
        match std::fs::symlink_metadata(root) {
            Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
                return Err(t("cli.mcpFailureSupervisor.unsafeDirectory"));
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => {}
        }
        let path = root.join("state.json");
        if !write
            && matches!(std::fs::symlink_metadata(&path),Err(error) if error.kind()==std::io::ErrorKind::NotFound)
        {
            return operation(&mut DurableState {
                version: 1,
                floor: initial_epoch(),
                entries: BTreeMap::new(),
            });
        }
        let _lock = poem_plugins::persistence::exclusive_lock(&root.join("state.lock"))?;
        let mut state = read_state(&path)?;
        let result = operation(&mut state)?;
        if write {
            if state.entries.len() > MAX_ENTRIES {
                return Err("MCP supervisor host budget is full; preserve isolated hosts and explicitly reset or remove unused state".into());
            }
            let bytes = serde_json::to_vec(&state).map_err(|e| e.to_string())?;
            if bytes.len() as u64 > MAX_BYTES {
                return Err("MCP supervisor metadata quota exceeded".into());
            }
            poem_config::private_file::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
        }
        Ok(result)
    }
    fn load(&mut self, name: &str, fingerprint: &str) -> Result<(), String> {
        if self.location.is_none() {
            if self
                .bindings
                .get(name)
                .is_some_and(|(current, _)| current != fingerprint)
            {
                self.entries.remove(name);
            }
            self.bindings
                .insert(name.into(), (fingerprint.into(), "initial".into()));
            return Ok(());
        }
        let key = self.key(name, fingerprint);
        let result=self.transaction(false,|state|{if !state.entries.contains_key(&key)&&state.entries.len()>=MAX_ENTRIES{return Err("MCP supervisor identity quota exhausted; new hosts are blocked until unused metadata is explicitly maintained".into());}Ok(state.entries.get(&key).cloned().unwrap_or_else(||Entry{epoch:state.floor.clone(),..Entry::default()}))});
        match result {
            Ok(entry) => {
                self.bindings
                    .insert(name.into(), (fingerprint.into(), entry.epoch.clone()));
                if entry.failures == 0 {
                    self.entries.remove(name);
                } else {
                    self.entries.insert(name.into(), entry);
                }
                self.persistence_error = None;
                self.host_errors.remove(name);
                Ok(())
            }
            Err(error) => {
                if error.contains("quota") {
                    self.host_errors.insert(name.into(), error.clone());
                } else {
                    self.persistence_error = Some(error.clone());
                }
                Err(error)
            }
        }
    }
    pub fn check(&mut self, name: &str, fingerprint: &str) -> Result<(), String> {
        if let Some(error) = self
            .persistence_error
            .as_ref()
            .or_else(|| self.host_errors.get(name))
        {
            return Err(t_with_params(
                "cli.mcpFailureSupervisor.unavailableRecovery",
                &[("error", error.as_str())],
            ));
        }
        self.load(name, fingerprint)?;
        if let Some(entry) = self.entries.get(name) {
            if entry.isolated {
                return Err(t("cli.mcpFailureSupervisor.isolatedAfterFailures"));
            }
            let remaining = entry.retry_at_ms.saturating_sub(now_ms());
            if remaining > 0 {
                return Err(t_with_params(
                    "cli.mcpFailureSupervisor.retryBackoff",
                    &[("remaining", remaining.to_string().as_str())],
                ));
            }
        }
        Ok(())
    }
    fn change(
        &mut self,
        name: &str,
        fingerprint: &str,
        reset: bool,
        success: bool,
        attempt_epoch: Option<&str>,
    ) {
        let observed = attempt_epoch.map(str::to_owned).unwrap_or_else(|| {
            self.bindings
                .get(name)
                .filter(|(current, _)| current == fingerprint)
                .map(|(_, epoch)| epoch.clone())
                .unwrap_or_else(|| "initial".into())
        });
        if success && !self.entries.contains_key(name) {
            return;
        }
        let apply = |entry: &mut Entry| {
            if !reset && entry.epoch != observed {
                return;
            }
            if reset {
                *entry = Entry {
                    epoch: uuid::Uuid::new_v4().to_string(),
                    ..Entry::default()
                };
            } else if success {
                if !entry.isolated {
                    entry.failures = 0;
                    entry.retry_at_ms = 0;
                }
            } else {
                entry.failures = entry.failures.saturating_add(1).min(5);
                entry.isolated = entry.failures >= 5;
                entry.retry_at_ms = now_ms().saturating_add((1u64 << entry.failures.min(6)) * 1000);
            }
        };
        if self.location.is_none() {
            let entry = self.entries.entry(name.into()).or_default();
            apply(entry);
            if entry.failures == 0 {
                self.entries.remove(name);
            }
            self.bindings
                .insert(name.into(), (fingerprint.into(), observed));
            return;
        }
        let key = self.key(name, fingerprint);
        let result = self.transaction(true, |state| {
            let mut entry = state.entries.get(&key).cloned().unwrap_or_else(|| Entry {
                epoch: state.floor.clone(),
                ..Entry::default()
            });
            if !reset && entry.epoch != observed {
                return Ok(entry);
            }
            apply(&mut entry);
            state.entries.insert(key, entry.clone());
            Ok(entry)
        });
        match result {
            Ok(entry) => {
                self.bindings
                    .insert(name.into(), (fingerprint.into(), entry.epoch.clone()));
                if entry.failures == 0 {
                    self.entries.remove(name);
                } else {
                    self.entries.insert(name.into(), entry);
                }
                self.persistence_error = None;
            }
            Err(error) => {
                if error.contains("quota") || error.contains("budget is full") {
                    self.host_errors.insert(name.into(), error);
                } else {
                    self.persistence_error = Some(error);
                }
            }
        }
    }
    pub fn attempt_epoch(&self, name: &str, fingerprint: &str) -> String {
        self.bindings
            .get(name)
            .filter(|(current, _)| current == fingerprint)
            .map(|(_, epoch)| epoch.clone())
            .unwrap_or_else(|| "initial".into())
    }
    pub fn failed_at(&mut self, name: &str, fingerprint: &str, epoch: &str) {
        self.change(name, fingerprint, false, false, Some(epoch));
    }
    pub fn succeeded_at(&mut self, name: &str, fingerprint: &str, epoch: &str) {
        self.change(name, fingerprint, false, true, Some(epoch));
    }
    pub fn reset_configured(&mut self, name: &str, fingerprint: &str) -> Result<(), String> {
        self.load(name, fingerprint)?;
        self.change(name, fingerprint, true, false, None);
        self.persistence_error
            .clone()
            .or_else(|| self.host_errors.get(name).cloned())
            .map_or(Ok(()), Err)
    }
    pub fn retain(&mut self, names: &BTreeSet<String>) {
        self.entries.retain(|name, _| names.contains(name));
        self.bindings.retain(|name, _| names.contains(name));
        self.host_errors.retain(|name, _| names.contains(name));
    }
    pub fn diagnostic(
        &self,
        name: &str,
    ) -> Option<poem_protocol::capability::McpHostSupervisorDiagnostic> {
        if self.persistence_error.is_some() || self.host_errors.contains_key(name) {
            return Some(poem_protocol::capability::McpHostSupervisorDiagnostic {
                state: "supervisor_unavailable".into(),
                consecutive_failures: 0,
                failure_budget: 5,
                retry_after_ms: 0,
                manual_retry_required: true,
            });
        }
        self.entries.get(name).map(|entry| {
            let remaining = entry.retry_at_ms.saturating_sub(now_ms());
            poem_protocol::capability::McpHostSupervisorDiagnostic {
                state: if entry.isolated {
                    "isolated"
                } else if remaining > 0 {
                    "retry_backoff"
                } else {
                    "retry_ready"
                }
                .into(),
                consecutive_failures: entry.failures,
                failure_budget: 5,
                retry_after_ms: remaining,
                manual_retry_required: entry.isolated,
            }
        })
    }
    pub fn status(&self, name: &str) -> Option<(&'static str, String)> {
        if let Some(error) = self
            .persistence_error
            .as_ref()
            .or_else(|| self.host_errors.get(name))
        {
            return Some((
                "supervisor_unavailable",
                t_with_params(
                    "cli.mcpFailureSupervisor.unavailableNoStart",
                    &[("error", error.as_str())],
                ),
            ));
        }
        self.entries.get(name).and_then(|entry| {
            let remaining = entry.retry_at_ms.saturating_sub(now_ms());
            if entry.isolated {
                Some((
                    "isolated",
                    t("cli.mcpFailureSupervisor.failureBudgetExhausted"),
                ))
            } else if remaining > 0 {
                Some((
                    "retry_backoff",
                    t_with_params(
                        "cli.mcpFailureSupervisor.retryAvailable",
                        &[
                            ("failures", entry.failures.to_string().as_str()),
                            ("remaining", remaining.to_string().as_str()),
                        ],
                    ),
                ))
            } else {
                None
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn configured(root: &Path) -> FailureSupervisor {
        let mut state = FailureSupervisor::default();
        state.configure(root.join("state"), root).unwrap();
        state
    }
    #[test]
    fn durable_isolation_survives_restart_and_needs_explicit_recovery() {
        let root = tempfile::tempdir().unwrap();
        let mut state = configured(root.path());
        state.check("host", "transport").unwrap();
        for _ in 0..5 {
            state.failed_at("host", "transport", "initial");
        }
        drop(state);
        let mut reopened = configured(root.path());
        assert!(reopened.check("host", "transport").is_err());
        assert_eq!(reopened.diagnostic("host").unwrap().state, "isolated");
        reopened.reset_configured("host", "transport").unwrap();
        drop(reopened);
        assert!(configured(root.path()).check("host", "transport").is_ok());
    }
    #[test]
    fn stale_attempt_cannot_resurrect_failure_after_manual_recovery() {
        let root = tempfile::tempdir().unwrap();
        let mut first = configured(root.path());
        first.check("host", "transport").unwrap();
        let epoch = first.attempt_epoch("host", "transport");
        let mut other = configured(root.path());
        other.reset_configured("host", "transport").unwrap();
        first.failed_at("host", "transport", &epoch);
        assert!(configured(root.path()).check("host", "transport").is_ok());
    }
    #[test]
    fn missing_query_does_not_allocate_and_corruption_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        let mut state = configured(root.path());
        state.check("host", "transport").unwrap();
        assert!(!root.path().join("state").exists());
        std::fs::create_dir(root.path().join("state")).unwrap();
        std::fs::write(root.path().join("state/state.json"), b"invalid").unwrap();
        assert!(state.check("host", "transport").is_err());
        assert!(state.reset_configured("host", "transport").is_err());
        assert_eq!(
            std::fs::read(root.path().join("state/state.json")).unwrap(),
            b"invalid"
        );
    }
    #[test]
    fn maintenance_requires_isolation_consent_and_removed_epoch_stays_absent() {
        let root = tempfile::tempdir().unwrap();
        let mut state = configured(root.path());
        state.check("old", "transport").unwrap();
        let old = state.attempt_epoch("old", "transport");
        for _ in 0..5 {
            state.failed_at("old", "transport", &old);
        }
        let current = BTreeMap::new();
        let snapshot = state.management_snapshot(&current).unwrap();
        let token = snapshot["snapshotToken"].as_str().unwrap();
        let id = snapshot["entries"][0]["id"].as_str().unwrap().to_string();
        assert!(
            state
                .maintain(&current, token, &[id.clone()], false, false)
                .is_err()
        );
        state.maintain(&current, token, &[id], false, true).unwrap();
        state.failed_at("old", "transport", &old);
        assert!(
            read_state(&root.path().join("state/state.json"))
                .unwrap()
                .entries
                .is_empty()
        );
    }
    #[test]
    fn corrupt_reset_rejects_changed_snapshot_and_preserves_new_absence_epoch() {
        let root = tempfile::tempdir().unwrap();
        let mut state = configured(root.path());
        std::fs::create_dir(root.path().join("state")).unwrap();
        let path = root.path().join("state/state.json");
        std::fs::write(&path, b"invalid").unwrap();
        let current = BTreeMap::new();
        let first = state.management_snapshot(&current).unwrap();
        std::fs::write(&path, b"changed").unwrap();
        assert!(
            state
                .maintain(
                    &current,
                    first["snapshotToken"].as_str().unwrap(),
                    &[],
                    true,
                    true
                )
                .is_err()
        );
        let latest = state.management_snapshot(&current).unwrap();
        state
            .maintain(
                &current,
                latest["snapshotToken"].as_str().unwrap(),
                &[],
                true,
                true,
            )
            .unwrap();
        state.failed_at("host", "transport", "initial");
        assert!(read_state(&path).unwrap().entries.is_empty());
    }
}

impl FailureSupervisor {
    fn management_raw(&self) -> Result<Option<Vec<u8>>, String> {
        let (root, _) = self
            .location
            .as_ref()
            .ok_or_else(|| t("cli.mcpFailureSupervisor.supervisorNotConfigured"))?;
        match std::fs::symlink_metadata(root) {
            Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
                return Err(t("cli.mcpFailureSupervisor.unsafeSupervisorDirectory"));
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => {}
        }
        let path = root.join("state.json");
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(t("cli.mcpFailureSupervisor.unsafeSupervisorMetadataLink"));
        }
        if meta.len() > 64 * 1024 * 1024 {
            return Err(t("cli.mcpFailureSupervisor.corruptMetadataTooLarge"));
        }
        let mut raw = vec![];
        std::fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(64 * 1024 * 1024 + 1)
            .read_to_end(&mut raw)
            .map_err(|e| e.to_string())?;
        if raw.len() > 64 * 1024 * 1024 {
            return Err(t("cli.mcpFailureSupervisor.changedBeyondReadBudget"));
        }
        Ok(Some(raw))
    }
    fn management_token(
        &self,
        raw: Option<&[u8]>,
        current: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let (root, scope) = self
            .location
            .as_ref()
            .ok_or_else(|| t("cli.mcpFailureSupervisor.supervisorNotConfigured"))?;
        let root = poem_plugins::identity::workspace_key(root)?;
        let content = raw.map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        let bytes =
            serde_json::to_vec(&(root, scope, content, current)).map_err(|e| e.to_string())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
    pub fn management_snapshot(
        &self,
        current: &BTreeMap<String, String>,
    ) -> Result<serde_json::Value, String> {
        let (root, scope) = self
            .location
            .as_ref()
            .ok_or_else(|| t("cli.mcpFailureSupervisor.supervisorNotConfigured"))?;
        let _lock = if root.join("state.json").exists() {
            Some(poem_plugins::persistence::exclusive_lock(
                &root.join("state.lock"),
            )?)
        } else {
            None
        };
        let raw = self.management_raw()?;
        let token = self.management_token(raw.as_deref(), current)?;
        let current_keys = current
            .iter()
            .map(|(name, fingerprint)| (self.key(name, fingerprint), name.clone()))
            .collect::<BTreeMap<_, _>>();
        match read_state(&root.join("state.json")) {
            Ok(state) => {
                let entries=state.entries.iter().map(|(id,entry)|serde_json::json!({"id":id,"serverName":current_keys.get(id).map(|name|poem_mcp::redact_diagnostic(name)),"configured":current_keys.contains_key(id),"failures":entry.failures,"isolated":entry.isolated,"retryAfterMs":entry.retry_at_ms.saturating_sub(now_ms()),"canRemove":!current_keys.contains_key(id)})).collect::<Vec<_>>();
                Ok(
                    serde_json::json!({"schemaVersion":1,"status":if raw.is_some(){"healthy"}else{"missing"},"snapshotToken":token,"workspaceIdentityHash":digest(scope),"entries":entries,"entryCount":state.entries.len(),"maxEntries":MAX_ENTRIES,"bytes":raw.as_ref().map_or(0,Vec::len),"maxBytes":MAX_BYTES,"containsTransportSecrets":false,"unmappedIdentityWarning":"Unmapped entries may belong to another workspace; removal is explicit and never automatic"}),
                )
            }
            Err(error) => Ok(
                serde_json::json!({"schemaVersion":1,"status":"corrupt","snapshotToken":token,"workspaceIdentityHash":digest(scope),"entries":[],"entryCount":null,"maxEntries":MAX_ENTRIES,"bytes":raw.as_ref().map_or(0,Vec::len),"maxBytes":MAX_BYTES,"containsTransportSecrets":false,"error":poem_mcp::redact_diagnostic(&error),"explicitResetRequired":true}),
            ),
        }
    }
    pub fn maintain(
        &mut self,
        current: &BTreeMap<String, String>,
        snapshot_token: &str,
        selected: &[String],
        reset_corrupt: bool,
        include_isolated: bool,
    ) -> Result<serde_json::Value, String> {
        if selected.len() > MAX_ENTRIES
            || selected
                .iter()
                .any(|id| id.len() != 64 || !id.bytes().all(|ch| ch.is_ascii_hexdigit()))
        {
            return Err(t("cli.mcpFailureSupervisor.invalidSelection"));
        }
        if !reset_corrupt && selected.is_empty() {
            return Err(t("cli.mcpFailureSupervisor.selectStale"));
        }
        let (root, _) = self
            .location
            .as_ref()
            .ok_or_else(|| t("cli.mcpFailureSupervisor.supervisorNotConfigured"))?;
        let root = root.clone();
        // Validate paths before creating/opening the shared lock.
        let _ = self.management_raw()?;
        let _lock = poem_plugins::persistence::exclusive_lock(&root.join("state.lock"))?;
        let raw = self.management_raw()?;
        if self.management_token(raw.as_deref(), current)? != snapshot_token {
            return Err(t("cli.mcpFailureSupervisor.stateChanged"));
        }
        let parsed = read_state(&root.join("state.json"));
        let mut state = if reset_corrupt {
            if parsed.is_ok() {
                return Err(t("cli.mcpFailureSupervisor.stateHealthy"));
            }
            if !include_isolated || !selected.is_empty() {
                return Err(t("cli.mcpFailureSupervisor.ackDiscardCorrupt"));
            }
            DurableState {
                version: 1,
                floor: uuid::Uuid::new_v4().to_string(),
                entries: BTreeMap::new(),
            }
        } else {
            parsed?
        };
        let selected = selected.iter().cloned().collect::<BTreeSet<_>>();
        let current_keys = current
            .iter()
            .map(|(name, fingerprint)| self.key(name, fingerprint))
            .collect::<BTreeSet<_>>();
        for id in &selected {
            let entry = state
                .entries
                .get(id)
                .ok_or_else(|| t("cli.mcpFailureSupervisor.selectedMissing"))?;
            if current_keys.contains(id) {
                return Err(t("cli.mcpFailureSupervisor.currentNotRemovable"));
            }
            if entry.isolated && !include_isolated {
                return Err(t("cli.mcpFailureSupervisor.selectedIsolated"));
            }
        }
        for id in &selected {
            state.entries.remove(id);
        }
        // A fresh global absence epoch prevents removed entries from being
        // recreated by an in-flight callback carrying an old initial epoch.
        state.floor = uuid::Uuid::new_v4().to_string();
        let bytes = serde_json::to_vec(&state).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(t("cli.mcpFailureSupervisor.remainsOverQuota"));
        }
        poem_config::private_file::write_atomic(&root.join("state.json"), &bytes)
            .map_err(|e| e.to_string())?;
        self.entries.clear();
        self.bindings.clear();
        self.host_errors.clear();
        self.persistence_error = None;
        Ok(
            serde_json::json!({"removed":selected.len(),"remaining":state.entries.len(),"corruptStateReset":reset_corrupt,"oldEpochsInvalidated":true,"startedHosts":0,"containsTransportSecrets":false}),
        )
    }
}
