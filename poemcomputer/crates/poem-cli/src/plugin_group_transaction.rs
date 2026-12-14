//! Cooperative, crash-recoverable transactions for a complete dependency plan.
//! No plugin execution, network access, or automatic restart occurs here. The caller
//! must verify artifact authority again before publication and hold this store lease.
use crate::plugin::index_revision;
use poem_config::commands::{
    PluginSettingSnapshot as Snapshot, PluginSettingsBatchGuard as SettingsGuard,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;
type Result<T> = std::result::Result<T, String>;

/// Only a routing hint. The recovery operation rechecks the complete directory
/// while the caller's common store lock is held.
pub(crate) fn has_group_journal(root: &Path) -> Result<bool> {
    let root = checked_absolute(root)?;
    let directory = root.join(".transactions");
    safe(&root, &directory)?;
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        safe(&root, &path)?;
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
            && path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with("group-")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Internal adapter for existing mutation/startup entrypoints that already hold
/// `.plugin-store.lock`. The borrowed handle stays live for this entire call;
/// no nested OS lock is acquired and the temporary lease cannot escape.
pub(crate) fn recover_with_held_lock(
    root: &Path,
    _held_lock: &File,
    expected_settings: Option<&Path>,
    preserve_current_settings: bool,
) -> Result<usize> {
    let lease = GroupStoreLock {
        root: checked_absolute(root)?,
        _file: None,
    };
    let Some(journal) = GroupJournal::open_pending(&lease, expected_settings)? else {
        return Ok(0);
    };
    if preserve_current_settings && journal.settings_path().is_some() {
        return Err(poem_i18n::t("cli.pluginGroup.recoveryBypassSettings"));
    }
    let committed = journal.is_committed();
    let mut guard = if let Some(path) = journal.settings_path() {
        Some(
            SettingsGuard::lock(path, &journal.settings_ids())
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    journal.recover(guard.as_mut()).map_err(|error| {
        if committed {
            format!("committed_recovery_pending: {error}")
        } else {
            error
        }
    })?;
    Ok(1)
}

/// Redacted metadata/setting-ownership diagnostics under the existing store lock.
/// This does not hash package payloads or claim their current execution readiness.
pub(crate) fn inspect_snapshot_with_held_lock(
    root: &Path,
    _held_lock: &File,
    path: &Path,
    bytes: &[u8],
    expected_settings: Option<&Path>,
) -> Result<Option<String>> {
    let lease = GroupStoreLock {
        root: checked_absolute(root)?,
        _file: None,
    };
    // The caller has already bounded and hashed these bytes. Never reopen the
    // journal here: the diagnostic conclusion must describe that exact snapshot.
    if lease.pending()?.as_slice() != [path.to_path_buf()] {
        return Err(poem_i18n::t("cli.pluginGroup.journalRoutingChanged"));
    }
    let journal =
        GroupJournal::from_snapshot(&lease, path.to_path_buf(), bytes, expected_settings)?;
    let guard = if let Some(path) = journal.settings_path() {
        match SettingsGuard::lock(path, &journal.settings_ids()) {
            Ok(guard) => Some(guard),
            Err(_) => return Ok(Some("settings_unavailable".into())),
        }
    } else {
        None
    };
    if journal.guard(guard.as_ref()).is_err() {
        return Ok(Some("settings_conflict".into()));
    }
    if journal.index_owned().is_err() {
        return Ok(Some("index_ownership_conflict".into()));
    }
    Ok(None)
}
#[cfg(test)]
const INDEX: &str = "installed_plugins.json";
const MAX_INDEX: usize = 4 * 1024 * 1024;
const MAX_JOURNAL: usize = 32 * 1024 * 1024;

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn conflict() -> String {
    "group_transaction_conflict: files or settings changed; recovery made no speculative overwrite"
        .into()
}
fn reparse(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

/// Compiled only into the unit-test executable. Production builds contain no
/// environment-controlled termination path or checkpoint calls.
#[cfg(test)]
fn crash_checkpoint(root: &Path, phase: &str) {
    let Ok(expected_root) = std::env::var("POEM_GROUP_CRASH_ROOT") else {
        return;
    };
    if std::env::var("POEM_GROUP_CRASH_PHASE").ok().as_deref() != Some(phase) {
        return;
    }
    if fs::canonicalize(expected_root).ok().as_deref() == Some(root) {
        std::process::exit(86);
    }
}

#[cfg(test)]
#[path = "plugin_group_crash_tests.rs"]
mod crash_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Vec<PackageChange>) {
        let temp = tempfile::tempdir().unwrap();
        let mut changes = vec![];
        for name in ["one", "two"] {
            let old = temp.path().join(name);
            let new = temp.path().join(format!(".install-{name}"));
            fs::create_dir(&old).unwrap();
            fs::create_dir(&new).unwrap();
            fs::write(old.join("payload.txt"), "old").unwrap();
            fs::write(new.join("payload.txt"), "new").unwrap();
            changes.push(PackageChange {
                id: name.into(),
                target_name: name.into(),
                staging_name: format!(".install-{name}"),
                expected_old: Some(PayloadFingerprint::capture(&old).unwrap()),
                expected_new: PayloadFingerprint::capture(&new).unwrap(),
            });
        }
        fs::write(temp.path().join(INDEX), b"old-index").unwrap();
        (temp, changes)
    }
    #[test]
    fn group_diagnostic_uses_hashed_snapshot_not_second_disk_read() {
        let (temp, changes) = fixture();
        let lease = GroupStoreLock::acquire(temp.path()).unwrap();
        let journal = GroupJournal::prepare(
            &lease,
            &"a".repeat(64),
            &changes,
            Some(&hash(b"old-index")),
            b"new-index",
            None,
        )
        .unwrap();
        let lock = File::open(temp.path().join(".plugin-store.lock")).unwrap();
        let bytes = fs::read(&journal.path).unwrap();
        assert_eq!(
            inspect_snapshot_with_held_lock(temp.path(), &lock, &journal.path, &bytes, None)
                .unwrap(),
            None
        );
        assert!(
            inspect_snapshot_with_held_lock(temp.path(), &lock, &journal.path, b"{}", None)
                .is_err()
        );
        fs::write(&journal.path, b"corrupted after snapshot").unwrap();
        assert_eq!(
            inspect_snapshot_with_held_lock(temp.path(), &lock, &journal.path, &bytes, None)
                .unwrap(),
            None
        );
        assert!(
            GroupJournal::open_pending(&lease, None).is_err(),
            "recovery must still read and validate the actual current journal"
        );
        assert_eq!(
            fs::read(&journal.path).unwrap(),
            b"corrupted after snapshot"
        );
    }
    #[test]
    fn group_transaction_two_packages_recover_together_after_reopen() {
        let (temp, mut changes) = fixture();
        // Equal payloads still have distinct publication/rollback locations.
        fs::write(temp.path().join(".install-one/payload.txt"), "old").unwrap();
        changes[0].expected_new =
            PayloadFingerprint::capture(&temp.path().join(".install-one")).unwrap();
        {
            let lease = GroupStoreLock::acquire(temp.path()).unwrap();
            let journal = GroupJournal::prepare(
                &lease,
                &"a".repeat(64),
                &changes,
                Some(&hash(b"old-index")),
                b"new-index",
                None,
            )
            .unwrap();
            journal.publish_packages(None).unwrap();
            journal.publish_index(b"new-index", None).unwrap();
        }
        let lease = GroupStoreLock::acquire_recovery(temp.path()).unwrap();
        GroupJournal::open_pending(&lease, None)
            .unwrap()
            .unwrap()
            .recover(None)
            .unwrap();
        for name in ["one", "two"] {
            assert_eq!(
                fs::read_to_string(temp.path().join(name).join("payload.txt")).unwrap(),
                "old"
            );
        }
        assert_eq!(fs::read(temp.path().join(INDEX)).unwrap(), b"old-index");
    }
    #[test]
    fn group_transaction_second_package_conflict_preserves_first() {
        let (temp, changes) = fixture();
        let lease = GroupStoreLock::acquire(temp.path()).unwrap();
        let journal = GroupJournal::prepare(
            &lease,
            &"a".repeat(64),
            &changes,
            Some(&hash(b"old-index")),
            b"new-index",
            None,
        )
        .unwrap();
        journal.publish_packages(None).unwrap();
        fs::write(temp.path().join("two/payload.txt"), "external edit").unwrap();
        assert!(journal.recover(None).is_err());
        assert_eq!(
            fs::read_to_string(temp.path().join("one/payload.txt")).unwrap(),
            "new"
        );
        assert_eq!(fs::read(temp.path().join(INDEX)).unwrap(), b"old-index");
    }
    #[test]
    fn group_transaction_foreign_index_blocks_whole_rollback() {
        let (temp, changes) = fixture();
        let lease = GroupStoreLock::acquire(temp.path()).unwrap();
        let mut collision = changes.clone();
        collision[1].target_name = "ONE".into();
        assert!(
            GroupJournal::prepare(
                &lease,
                &"a".repeat(64),
                &collision,
                Some(&hash(b"old-index")),
                b"new-index",
                None
            )
            .is_err()
        );
        let journal = GroupJournal::prepare(
            &lease,
            &"a".repeat(64),
            &changes,
            Some(&hash(b"old-index")),
            b"new-index",
            None,
        )
        .unwrap();
        journal.publish_packages(None).unwrap();
        fs::write(temp.path().join(INDEX), b"external-index").unwrap();
        assert!(journal.recover(None).is_err());
        for name in ["one", "two"] {
            assert_eq!(
                fs::read_to_string(temp.path().join(name).join("payload.txt")).unwrap(),
                "new"
            );
        }
    }
    #[test]
    fn group_transaction_commit_requires_forward_settings_and_keeps_new_packages() {
        let (temp, changes) = fixture();
        let settings = temp.path().join("settings.json");
        poem_config::commands::mutate_json_config_atomic(&settings, |root| {
            root.insert("theme".into(), "dark".into());
            Ok(())
        })
        .unwrap();
        let lease = GroupStoreLock::acquire(temp.path()).unwrap();
        let mut guard = SettingsGuard::lock(&settings, &["one".into(), "two".into()]).unwrap();
        let before = guard.snapshots().unwrap();
        let next = guard
            .prepare(&BTreeMap::from([
                ("one".into(), Some(true.into())),
                ("two".into(), Some(true.into())),
            ]))
            .unwrap();
        let mut journal = GroupJournal::prepare(
            &lease,
            &"a".repeat(64),
            &changes,
            Some(&hash(b"old-index")),
            b"new-index",
            Some((&guard, next.clone())),
        )
        .unwrap();
        journal.publish_packages(Some(&guard)).unwrap();
        journal.publish_index(b"new-index", Some(&guard)).unwrap();
        assert!(journal.mark_committed(Some(&guard)).is_err());
        guard.publish_prepared(&before, &next, || Ok(())).unwrap();
        journal.mark_committed(Some(&guard)).unwrap();
        journal.recover(Some(&mut guard)).unwrap();
        for name in ["one", "two"] {
            assert_eq!(
                fs::read_to_string(temp.path().join(name).join("payload.txt")).unwrap(),
                "new"
            );
        }
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["enabledPlugins"]["one"], true);
    }
    #[test]
    fn group_transaction_settings_conflict_blocks_publication_before_first_move() {
        let (temp, changes) = fixture();
        let settings = temp.path().join("settings.json");
        poem_config::commands::mutate_json_config_atomic(&settings, |_| Ok(())).unwrap();
        let lease = GroupStoreLock::acquire(temp.path()).unwrap();
        let ids = ["one".into(), "two".into()];
        let guard = SettingsGuard::lock(&settings, &ids).unwrap();
        let next = guard
            .prepare(&BTreeMap::from([
                ("one".into(), Some(true.into())),
                ("two".into(), Some(true.into())),
            ]))
            .unwrap();
        let journal = GroupJournal::prepare(
            &lease,
            &"a".repeat(64),
            &changes,
            Some(&hash(b"old-index")),
            b"new-index",
            Some((&guard, next)),
        )
        .unwrap();
        drop(guard);
        poem_config::commands::mutate_json_config_atomic(&settings, |root| {
            root.insert("enabledPlugins".into(), serde_json::json!({"one":false}));
            Ok(())
        })
        .unwrap();
        let guard = SettingsGuard::lock(&settings, &ids).unwrap();
        assert!(journal.publish_packages(Some(&guard)).is_err());
        for name in ["one", "two"] {
            assert_eq!(
                fs::read_to_string(temp.path().join(name).join("payload.txt")).unwrap(),
                "old"
            );
        }
    }
    #[test]
    fn group_transaction_recovers_through_management_and_startup_entrypoints() {
        for committed in [false, true] {
            let (temp, changes) = fixture();
            let config = temp.path().join(".poemrc.json");
            fs::write(&config, r#"{"language":"en"}"#).unwrap();
            let mut context = crate::CliContext::snapshot().with_workspace_root(temp.path());
            context.allow_write = true;
            context.runtime_config = poem_config::ResolvedConfig::new(
                poem_config::ProjectConfig::default(),
                vec![config],
            );
            context
                .config
                .insert("plugins.dir".into(), temp.path().display().to_string());
            {
                let lease = GroupStoreLock::acquire(temp.path()).unwrap();
                let mut journal = GroupJournal::prepare(
                    &lease,
                    &"a".repeat(64),
                    &changes,
                    Some(&hash(b"old-index")),
                    b"new-index",
                    None,
                )
                .unwrap();
                journal.publish_packages(None).unwrap();
                journal.publish_index(b"new-index", None).unwrap();
                if committed {
                    journal.mark_committed(None).unwrap();
                }
            }
            assert!(crate::plugin::plugin_recovery_pending(&context));
            let report = crate::plugin::inspect_plugin_recovery(&context);
            assert!(report.pending && !report.busy);
            assert_eq!(report.records.len(), 1);
            assert!(report.records[0].record_valid);
            assert!(report.records[0].error.is_none());
            let diagnostic = serde_json::to_string(&report).unwrap();
            assert!(!diagnostic.contains("old-index") && !diagnostic.contains("new-index"));
            if committed {
                assert_eq!(
                    crate::plugin::recover_pending_transactions(&mut context).unwrap(),
                    1
                );
            } else {
                crate::plugin::render_plugin(&mut context, &["recover".into()]).unwrap();
            }
            assert!(!crate::plugin::plugin_recovery_pending(&context));
            for name in ["one", "two"] {
                assert_eq!(
                    fs::read_to_string(temp.path().join(name).join("payload.txt")).unwrap(),
                    if committed { "new" } else { "old" }
                );
            }
        }
    }
}
/// Reject reparse points in every existing ancestor, including the root itself.
fn checked_absolute(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("transaction path must be absolute and normalized".into());
    }
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(m) if reparse(&m) || m.file_type().is_symlink() => {
                return Err("transaction path contains a reparse point".into());
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    if path.exists() {
        return fs::canonicalize(path).map_err(|e| e.to_string());
    }
    let parent = path.parent().ok_or("transaction path has no parent")?;
    Ok(checked_absolute(parent)?.join(path.file_name().ok_or("transaction path has no name")?))
}
fn safe(root: &Path, path: &Path) -> Result<()> {
    let actual = checked_absolute(path)?;
    if actual == root || !actual.starts_with(root) {
        return Err("transaction path escapes managed store".into());
    }
    Ok(())
}
fn name_ok(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name.ends_with(['.', ' '])
        || name == "."
        || name == ".."
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
    {
        return false;
    }
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && matches!(base.as_bytes()[3], b'1'..=b'9'))
}
fn read(root: &Path, path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    safe(root, path)?;
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("expected regular metadata file".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("transaction metadata budget exceeded".into());
    }
    Ok(Some(bytes))
}
fn atomic(root: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    safe(root, path)?;
    poem_config::private_file::write_atomic(path, bytes).map_err(|e| e.to_string())
}
fn move_dir(root: &Path, from: &Path, to: &Path) -> Result<()> {
    safe(root, from)?;
    safe(root, to)?;
    if to.exists() {
        return Err(conflict());
    }
    fs::rename(from, to).map_err(|e| e.to_string())
}

/// Receipt is excluded by the package content hash and therefore bound separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayloadFingerprint {
    pub content_sha256: String,
    pub receipt_sha256: Option<String>,
}
impl PayloadFingerprint {
    pub fn capture(root: &Path) -> Result<Self> {
        let root = checked_absolute(root)?;
        let content_sha256 =
            crate::plugin::plugin_content_fingerprint(&root).map_err(|e| e.to_string())?;
        let receipt = root.join(poem_plugins::install_receipt::FILE_NAME);
        let receipt_sha256 = read(&root, &receipt, 16 * 1024)?.map(|b| hash(&b));
        Ok(Self {
            content_sha256,
            receipt_sha256,
        })
    }
    fn valid(&self) -> bool {
        digest_ok(&self.content_sha256) && self.receipt_sha256.as_ref().is_none_or(|s| digest_ok(s))
    }
}
fn payload(root: &Path, path: &Path) -> Result<Option<PayloadFingerprint>> {
    safe(root, path)?;
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => PayloadFingerprint::capture(path).map(Some),
        Ok(_) => Err("package path is not a directory".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
#[derive(Clone, Debug)]
pub struct PackageChange {
    pub id: String,
    pub target_name: String,
    pub staging_name: String,
    pub expected_old: Option<PayloadFingerprint>,
    pub expected_new: PayloadFingerprint,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    target: String,
    staging: String,
    recovery: String,
    failed: String,
    old: Option<PayloadFingerprint>,
    new: PayloadFingerprint,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Prepared,
    Committed,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    path: PathBuf,
    before: BTreeMap<String, Snapshot>,
    desired_forward: BTreeMap<String, Snapshot>,
    writes: BTreeMap<String, Vec<Snapshot>>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    transaction_id: String,
    store: PathBuf,
    phase: Phase,
    plan_sha256: String,
    entries: Vec<Entry>,
    index_before: Option<Vec<u8>>,
    index_before_sha256: Option<String>,
    index_after_sha256: String,
    settings: Option<Settings>,
    #[serde(default)]
    index_ownership: Option<IndexOwnership>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexOwnership {
    before: index_revision::Snapshot,
    forward: index_revision::Snapshot,
    rollback: index_revision::Snapshot,
}
impl IndexOwnership {
    fn writes(&self) -> Vec<index_revision::Snapshot> {
        vec![self.forward.clone(), self.rollback.clone()]
    }
}

/// Uses exactly the same persistent OS-lock inode as the single-package installer.
/// Fresh acquisition refuses every pending journal. Recovery permits one known group.
pub struct GroupStoreLock {
    root: PathBuf,
    _file: Option<File>,
}
impl GroupStoreLock {
    /// Scope a lease to an already held common store lock. Internal callers must
    /// pass the lock for this store; the temporary lease cannot outlive the call.
    pub(crate) fn with_held_lock<T>(
        root: &Path,
        _held_lock: &File,
        action: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let lease = Self {
            root: checked_absolute(root)?,
            _file: None,
        };
        if !lease.pending()?.is_empty() {
            return Err("pending transaction requires recovery before publication".into());
        }
        action(&lease)
    }
    #[cfg(test)]
    pub fn acquire(root: &Path) -> Result<Self> {
        Self::lock(root, false)
    }
    #[cfg(test)]
    pub fn acquire_recovery(root: &Path) -> Result<Self> {
        Self::lock(root, true)
    }
    #[cfg(test)]
    fn lock(root: &Path, recovery: bool) -> Result<Self> {
        let root = checked_absolute(root)?;
        if !root.is_dir() {
            return Err("managed store does not exist".into());
        }
        safe(&root, &root.join(".plugin-store.lock"))?;
        let file = poem_plugins::persistence::exclusive_lock(&root.join(".plugin-store.lock"))?;
        let lease = Self {
            root,
            _file: Some(file),
        };
        let pending = lease.pending()?;
        if (!recovery && !pending.is_empty()) || pending.len() > 1 {
            return Err("pending transaction requires explicit recovery".into());
        }
        if pending.iter().any(|p| {
            !p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with("group-")
        }) {
            return Err("single or unknown transaction requires its own recovery".into());
        }
        Ok(lease)
    }
    fn pending(&self) -> Result<Vec<PathBuf>> {
        crate::plugin_repair_fence::ensure_clear(&self.root)?;
        let dir = self.root.join(".transactions");
        safe(&self.root, &dir)?;
        if !dir.exists() {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = item.map_err(|e| e.to_string())?.path();
            safe(&self.root, &path)?;
            // Unknown entries are intentionally not ignored.
            if path.extension().is_none_or(|e| e != "json") {
                return Err("unknown transaction-directory entry".into());
            }
            out.push(path);
            if out.len() > 1 {
                return Err("multiple pending transactions require review".into());
            }
        }
        Ok(out)
    }
}
/// The borrowed lease cannot be released while a journal is live.
pub struct GroupJournal<'a> {
    lease: &'a GroupStoreLock,
    path: PathBuf,
    record: Record,
}
impl<'a> GroupJournal<'a> {
    /// `desired_forward` must be produced by this exact guard's `prepare` method.
    /// `expected_index_before` is an absence-aware digest pinned by the caller's plan.
    #[cfg(test)]
    pub fn prepare(
        lease: &'a GroupStoreLock,
        plan_sha256: &str,
        changes: &[PackageChange],
        expected_index_before: Option<&str>,
        index_after: &[u8],
        settings: Option<(&SettingsGuard, BTreeMap<String, Snapshot>)>,
    ) -> Result<Self> {
        let expected = index_revision::snapshot(&lease.root)?;
        if expected.digest.as_deref() != expected_index_before {
            return Err(conflict());
        }
        Self::prepare_with_index_snapshot(
            lease,
            plan_sha256,
            changes,
            &expected,
            index_after,
            settings,
        )
    }
    /// Production callers pin both the absence-aware digest and cooperative
    /// writer token at the start of preparation, before retiring old hosts.
    pub fn prepare_with_index_snapshot(
        lease: &'a GroupStoreLock,
        plan_sha256: &str,
        changes: &[PackageChange],
        expected_index_before: &index_revision::Snapshot,
        index_after: &[u8],
        settings: Option<(&SettingsGuard, BTreeMap<String, Snapshot>)>,
    ) -> Result<Self> {
        if !lease.pending()?.is_empty() {
            return Err("pending transaction".into());
        }
        if !digest_ok(plan_sha256)
            || changes.is_empty()
            || changes.len() > 64
            || index_after.len() > MAX_INDEX
        {
            return Err("invalid group transaction budget or digest".into());
        }
        let captured = index_revision::capture(&lease.root)?;
        if &captured.state != expected_index_before {
            return Err(conflict());
        }
        let index_ownership = IndexOwnership {
            before: captured.state,
            forward: index_revision::prepare(Some(index_after))?,
            rollback: index_revision::prepare(captured.bytes.as_deref())?,
        };
        let before = captured.bytes;
        let txid = Uuid::new_v4().to_string();
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut entries = vec![];
        for (i, change) in changes.iter().enumerate() {
            if change.id.is_empty()
                || change.id.len() > 2048
                || change.id.chars().any(char::is_control)
                || !ids.insert(change.id.clone())
                || !name_ok(&change.target_name)
                || change.target_name.starts_with('.')
                || !name_ok(&change.staging_name)
                || !change.staging_name.starts_with(".install-")
                || !names.insert(change.target_name.to_ascii_lowercase())
                || !names.insert(change.staging_name.to_ascii_lowercase())
                || !change.expected_new.valid()
                || change.expected_old.as_ref().is_some_and(|p| !p.valid())
            {
                return Err("invalid or overlapping group package identity".into());
            }
            entries.push(Entry {
                id: change.id.clone(),
                target: change.target_name.clone(),
                staging: change.staging_name.clone(),
                recovery: format!("group-{txid}-{i}"),
                failed: format!("failed-group-{txid}-{i}"),
                old: change.expected_old.clone(),
                new: change.expected_new.clone(),
            });
        }
        let settings = if let Some((guard, desired_forward)) = settings {
            let path = checked_absolute(guard.path())?;
            let before = guard.snapshots().map_err(|e| e.to_string())?;
            if desired_forward.is_empty() || desired_forward.keys().any(|k| !before.contains_key(k))
            {
                return Err("forward settings must be a nonempty subset of locked keys".into());
            }
            let mut writes = BTreeMap::new();
            for (id, value) in &desired_forward {
                writes.insert(id.clone(), vec![value.clone()]);
            }
            guard
                .verify_owned(&before, &writes)
                .map_err(|e| e.to_string())?;
            Some(Settings {
                path,
                before,
                desired_forward,
                writes,
            })
        } else {
            None
        };
        for dir in [lease.root.join(".transactions"), lease.root.join(".trash")] {
            safe(&lease.root, &dir)?;
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            safe(&lease.root, &dir)?;
        }
        let record = Record {
            version: 2,
            transaction_id: txid.clone(),
            store: lease.root.clone(),
            phase: Phase::Prepared,
            plan_sha256: plan_sha256.into(),
            entries,
            index_before_sha256: before.as_ref().map(|b| hash(b)),
            index_before: before,
            index_after_sha256: hash(index_after),
            settings,
            index_ownership: Some(index_ownership),
        };
        let journal = Self {
            path: lease
                .root
                .join(".transactions")
                .join(format!("group-{txid}.json")),
            lease,
            record,
        };
        journal.validate_record(None)?;
        for entry in &journal.record.entries {
            let (target, staging, recovery, failed) = journal.paths(entry);
            if payload(&lease.root, &target)? != entry.old
                || payload(&lease.root, &staging)? != Some(entry.new.clone())
                || recovery.exists()
                || failed.exists()
            {
                return Err(conflict());
            }
        }
        journal.save()?;
        #[cfg(test)]
        crash_checkpoint(&lease.root, "prepared");
        Ok(journal)
    }
    pub fn open_pending(
        lease: &'a GroupStoreLock,
        expected_settings: Option<&Path>,
    ) -> Result<Option<Self>> {
        let paths = lease.pending()?;
        let Some(path) = paths.into_iter().next() else {
            return Ok(None);
        };
        let bytes = read(&lease.root, &path, MAX_JOURNAL)?.ok_or("pending journal disappeared")?;
        Self::from_snapshot(lease, path, &bytes, expected_settings).map(Some)
    }
    fn from_snapshot(
        lease: &'a GroupStoreLock,
        path: PathBuf,
        bytes: &[u8],
        expected_settings: Option<&Path>,
    ) -> Result<Self> {
        safe(&lease.root, &path)?;
        if bytes.len() > MAX_JOURNAL {
            return Err("group journal budget exceeded".into());
        }
        let record: Record = serde_json::from_slice(bytes).map_err(|_| "invalid group journal")?;
        if record.version != 2 || record.index_ownership.is_none() {
            return Err("legacy_index_ownership_unavailable: group journal cannot prove index writer ownership; recovery evidence preserved".into());
        }
        let journal = Self {
            lease,
            path,
            record,
        };
        journal.validate_record(expected_settings)?;
        Ok(journal)
    }
    fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec(&self.record).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_JOURNAL {
            return Err("group journal budget exceeded".into());
        }
        atomic(&self.lease.root, &self.path, &bytes)
    }
    fn paths(&self, e: &Entry) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        (
            self.lease.root.join(&e.target),
            self.lease.root.join(&e.staging),
            self.lease.root.join(".trash").join(&e.recovery),
            self.lease.root.join(".trash").join(&e.failed),
        )
    }
    fn validate_record(&self, expected_settings: Option<&Path>) -> Result<()> {
        let r = &self.record;
        if r.version != 2
            || Uuid::parse_str(&r.transaction_id).is_err()
            || r.store != self.lease.root
            || !digest_ok(&r.plan_sha256)
            || !digest_ok(&r.index_after_sha256)
            || r.entries.is_empty()
            || r.entries.len() > 64
            || r.index_before.as_ref().is_some_and(|b| b.len() > MAX_INDEX)
            || r.index_before.as_ref().map(|b| hash(b)) != r.index_before_sha256
            || self.path.file_name().unwrap_or_default()
                != format!("group-{}.json", r.transaction_id).as_str()
        {
            return Err("invalid group journal binding".into());
        }
        let ownership = r
            .index_ownership
            .as_ref()
            .ok_or("missing index ownership")?;
        if !index_revision::valid(&ownership.before, true)
            || !index_revision::valid(&ownership.forward, false)
            || !index_revision::valid(&ownership.rollback, false)
            || ownership.before.digest != r.index_before_sha256
            || ownership.forward.digest.as_deref() != Some(r.index_after_sha256.as_str())
            || ownership.rollback.digest != r.index_before_sha256
            || ownership.before.token == ownership.forward.token
            || ownership.before.token == ownership.rollback.token
            || ownership.forward.token == ownership.rollback.token
        {
            return Err("invalid group index ownership binding".into());
        }
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for (i, e) in r.entries.iter().enumerate() {
            if !ids.insert(&e.id)
                || e.id.is_empty()
                || e.id.len() > 2048
                || e.id.chars().any(char::is_control)
                || !name_ok(&e.target)
                || e.target.starts_with('.')
                || !name_ok(&e.staging)
                || !e.staging.starts_with(".install-")
                || !names.insert(e.target.to_ascii_lowercase())
                || !names.insert(e.staging.to_ascii_lowercase())
                || e.recovery != format!("group-{}-{i}", r.transaction_id)
                || e.failed != format!("failed-group-{}-{i}", r.transaction_id)
                || !e.new.valid()
                || e.old.as_ref().is_some_and(|p| !p.valid())
            {
                return Err("invalid group journal entry".into());
            }
            let (a, b, c, d) = self.paths(e);
            for p in [&a, &b, &c, &d] {
                safe(&self.lease.root, p)?;
            }
        }
        if let Some(s) = &r.settings {
            if checked_absolute(&s.path)? != s.path
                || s.before.is_empty()
                || s.before.len() > 128
                || s.desired_forward.is_empty()
                || s.desired_forward.keys().any(|k| !s.before.contains_key(k))
                || s.writes.keys().any(|k| !s.before.contains_key(k))
                || s.writes.values().any(|v| v.len() > 128)
                || s.desired_forward
                    .iter()
                    .any(|(k, v)| !s.writes.get(k).is_some_and(|w| w.contains(v)))
            {
                return Err("invalid group settings snapshots".into());
            }
            if let Some(expected) = expected_settings {
                if checked_absolute(expected)? != s.path {
                    return Err("different settings context".into());
                }
            } else if self.path.exists() {
                return Err("expected settings context required for recovery".into());
            }
        } else if expected_settings.is_some() { /* Caller may supply context even with no settings changes. */
        }
        Ok(())
    }
    fn guard<'b>(&self, guard: Option<&'b SettingsGuard>) -> Result<Option<&'b SettingsGuard>> {
        match (&self.record.settings, guard) {
            (None, _) => Ok(None),
            (Some(s), Some(g)) if checked_absolute(g.path())? == s.path => {
                g.verify_owned(&s.before, &s.writes)
                    .map_err(|e| e.to_string())?;
                Ok(Some(g))
            }
            _ => Err("matching settings guard required".into()),
        }
    }
    fn index_owned(&self) -> Result<()> {
        let ownership = self
            .record
            .index_ownership
            .as_ref()
            .ok_or("missing index ownership")?;
        index_revision::verify_owned(&self.lease.root, &ownership.before, &ownership.writes())?;
        Ok(())
    }
    /// Validate *all* entries before changing the first one. Allows interrupted rollback.
    fn rollback_layout(&self) -> Result<()> {
        for e in &self.record.entries {
            let (t, s, r, f) = self.paths(e);
            let target = payload(&self.lease.root, &t)?;
            let stage = payload(&self.lease.root, &s)?;
            let backup = payload(&self.lease.root, &r)?;
            let failed = payload(&self.lease.root, &f)?;
            if stage.as_ref().is_some_and(|v| v != &e.new)
                || backup.as_ref().is_some_and(|v| Some(v) != e.old.as_ref())
                || failed.as_ref().is_some_and(|v| v != &e.new)
            {
                return Err(conflict());
            }
            let old_at_target = e.old.is_some() && target == e.old && backup.is_none();
            let new_at_target = target.as_ref() == Some(&e.new);
            if target.is_some() && !old_at_target && !new_at_target {
                return Err(conflict());
            }
            if e.old.is_some() && !(old_at_target ^ backup.is_some()) {
                return Err(conflict());
            }
            if e.old.is_none() && backup.is_some() {
                return Err(conflict());
            }
            // Exactly one copy of the prepared payload survives throughout rollback.
            if usize::from(stage.is_some())
                + usize::from(new_at_target && !old_at_target)
                + usize::from(failed.is_some())
                != 1
            {
                return Err(conflict());
            }
            if old_at_target && backup.is_some() {
                return Err(conflict());
            }
        }
        Ok(())
    }
    pub fn publish_packages(&self, guard: Option<&SettingsGuard>) -> Result<()> {
        if self.record.phase != Phase::Prepared {
            return Err("group already committed".into());
        }
        self.guard(guard)?;
        self.index_owned()?;
        self.rollback_layout()?;
        // Only pristine entries can be published; interrupted publication is recovered.
        for e in &self.record.entries {
            let (t, s, r, f) = self.paths(e);
            if payload(&self.lease.root, &t)? != e.old
                || payload(&self.lease.root, &s)? != Some(e.new.clone())
                || r.exists()
                || f.exists()
            {
                return Err(conflict());
            }
        }
        for (_index, e) in self.record.entries.iter().enumerate() {
            let (t, s, r, _) = self.paths(e);
            if e.old.is_some() {
                move_dir(&self.lease.root, &t, &r)?;
                #[cfg(test)]
                crash_checkpoint(&self.lease.root, &format!("old-moved-{_index}"));
            }
            move_dir(&self.lease.root, &s, &t)?;
            #[cfg(test)]
            crash_checkpoint(&self.lease.root, &format!("new-moved-{_index}"));
        }
        Ok(())
    }
    pub fn publish_index(&self, after: &[u8], guard: Option<&SettingsGuard>) -> Result<()> {
        if self.record.phase != Phase::Prepared
            || after.len() > MAX_INDEX
            || hash(after) != self.record.index_after_sha256
        {
            return Err("invalid forward index".into());
        }
        self.guard(guard)?;
        self.index_owned()?;
        let ownership = self
            .record
            .index_ownership
            .as_ref()
            .ok_or("missing index ownership")?;
        index_revision::publish(
            &self.lease.root,
            &ownership.before,
            &ownership.writes(),
            &ownership.forward,
            Some(after),
            || {
                #[cfg(test)]
                crash_checkpoint(&self.lease.root, "index-version-written");
                Ok(())
            },
        )?;
        #[cfg(test)]
        crash_checkpoint(&self.lease.root, "index-written");
        Ok(())
    }
    /// Persist restoration tokens before BatchGuard publishes its version-first write.
    /// Forward settings are already recorded by prepare and never replaced here.
    pub fn record_settings_write(&mut self, next: &BTreeMap<String, Snapshot>) -> Result<()> {
        if self.record.phase != Phase::Prepared {
            return Err("group already committed".into());
        }
        let s = self
            .record
            .settings
            .as_mut()
            .ok_or("group has no settings")?;
        if next.is_empty() || next.keys().any(|k| !s.before.contains_key(k)) {
            return Err("invalid settings write set".into());
        }
        for (k, v) in next {
            let writes = s.writes.entry(k.clone()).or_default();
            if !writes.contains(v) {
                if writes.len() >= 128 {
                    return Err("settings recovery write budget exhausted".into());
                }
                writes.push(v.clone());
            }
        }
        self.save()
    }
    fn verify_forward(&self, guard: Option<&SettingsGuard>) -> Result<()> {
        self.guard(guard)?;
        for e in &self.record.entries {
            let (t, s, r, f) = self.paths(e);
            if payload(&self.lease.root, &t)? != Some(e.new.clone())
                || payload(&self.lease.root, &r)? != e.old
                || s.exists()
                || f.exists()
            {
                return Err(conflict());
            }
        }
        if index_revision::snapshot(&self.lease.root)?
            != self
                .record
                .index_ownership
                .as_ref()
                .ok_or("missing index ownership")?
                .forward
        {
            return Err(conflict());
        }
        if let Some(s) = &self.record.settings {
            let mut expected = s.before.clone();
            expected.extend(s.desired_forward.clone());
            if guard.unwrap().snapshots().map_err(|e| e.to_string())? != expected {
                return Err(conflict());
            }
        }
        Ok(())
    }
    pub fn mark_committed(&mut self, guard: Option<&SettingsGuard>) -> Result<()> {
        self.verify_forward(guard)?;
        self.record.phase = Phase::Committed;
        // A failed durable replacement may have published the committed marker.
        // Never let this in-memory handle roll back an uncertain commit; reopen
        // the journal under the store lease to resolve its persisted phase.
        self.save()?;
        #[cfg(test)]
        crash_checkpoint(&self.lease.root, "committed");
        Ok(())
    }
    /// A failure here means committed-but-recovery-pending, never permission to roll back.
    pub fn finish_committed(self, guard: Option<&SettingsGuard>) -> Result<()> {
        if self.record.phase != Phase::Committed {
            return Err("group is not committed".into());
        }
        self.verify_forward(guard)?;
        self.remove()?;
        #[cfg(test)]
        crash_checkpoint(&self.lease.root, "committed-cleaned");
        Ok(())
    }
    fn remove(&self) -> Result<()> {
        safe(&self.lease.root, &self.path)?;
        fs::remove_file(&self.path).map_err(|e| e.to_string())
    }
    pub fn is_committed(&self) -> bool {
        self.record.phase == Phase::Committed
    }
    pub fn settings_path(&self) -> Option<&Path> {
        self.record.settings.as_ref().map(|s| s.path.as_path())
    }
    pub fn settings_ids(&self) -> Vec<String> {
        self.record
            .settings
            .as_ref()
            .map(|s| s.before.keys().cloned().collect())
            .unwrap_or_default()
    }
    /// Caller re-locks settings after any poisoned write. Conflicts preserve evidence.
    pub fn recover(mut self, mut guard: Option<&mut SettingsGuard>) -> Result<()> {
        if self.is_committed() {
            return self.finish_committed(guard.as_deref());
        }
        self.guard(guard.as_deref())?;
        self.index_owned()?;
        self.rollback_layout()?;
        // No filesystem mutation has happened before complete group validation above.
        for (_index, e) in self.record.entries.iter().enumerate().rev() {
            let (t, s, r, f) = self.paths(e);
            if r.exists() || e.old.is_none() {
                if t.exists() {
                    move_dir(&self.lease.root, &t, &f)?;
                    #[cfg(test)]
                    crash_checkpoint(
                        &self.lease.root,
                        &format!("rollback-new-quarantined-{_index}"),
                    );
                }
                if r.exists() {
                    move_dir(&self.lease.root, &r, &t)?;
                    #[cfg(test)]
                    crash_checkpoint(&self.lease.root, &format!("rollback-old-restored-{_index}"));
                }
            }
            if s.exists() {
                move_dir(&self.lease.root, &s, &f)?;
                #[cfg(test)]
                crash_checkpoint(
                    &self.lease.root,
                    &format!("rollback-stage-quarantined-{_index}"),
                );
            }
        }
        let ownership = self
            .record
            .index_ownership
            .as_ref()
            .ok_or("missing index ownership")?;
        // Rollback's exact intent is already durable in the initial journal;
        // retries reuse it rather than fabricating unrecorded revision tokens.
        index_revision::publish(
            &self.lease.root,
            &ownership.before,
            &ownership.writes(),
            &ownership.rollback,
            self.record.index_before.as_deref(),
            || {
                #[cfg(test)]
                crash_checkpoint(&self.lease.root, "rollback-index-version-restored");
                Ok(())
            },
        )?;
        #[cfg(test)]
        crash_checkpoint(&self.lease.root, "rollback-index-restored");
        if let Some(g) = guard.as_mut() {
            if let Some(s) = &self.record.settings {
                let changes: BTreeMap<_, _> = s
                    .before
                    .iter()
                    .map(|(k, v)| (k.clone(), v.value.clone()))
                    .collect();
                let expected = g.snapshots().map_err(|e| e.to_string())?;
                // Values may already be restored after a crash; tokens remain owned.
                if expected.iter().any(|(k, v)| v.value != s.before[k].value) {
                    let next = g.prepare(&changes).map_err(|e| e.to_string())?;
                    self.record_settings_write(&next)?;
                    #[cfg(test)]
                    crash_checkpoint(&self.lease.root, "rollback-settings-prepared");
                    g.publish_prepared(&expected, &next, || {
                        #[cfg(test)]
                        crash_checkpoint(&self.lease.root, "rollback-settings-version-restored");
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;
                    #[cfg(test)]
                    crash_checkpoint(&self.lease.root, "rollback-settings-values-restored");
                }
            }
        }
        self.remove()
    }
}
