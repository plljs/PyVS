//! Explicit, data-only public storage migrations. No scripts are ever executed.
//! Cooperating readers/writers fail closed while a journal is pending. This is a
//! locked multi-file protocol with crash recovery, not a single-rename transaction.
use super::*;
use serde::{Deserialize, Serialize};

pub const MAX_BACKUPS: usize = 8;
pub const MAX_BACKUP_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_TOTAL_BACKUP_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCHEMA_VERSION: u32 = 1_000_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub current_version: u32,
    pub target_version: u32,
    pub revision: String,
    pub pending: bool,
    pub backup_available: bool,
    pub migration_required: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredValue {
    pub exists: bool,
    pub value: Value,
    pub revision: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub status: Status,
    pub values: BTreeMap<String, StoredValue>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub revision: String,
    pub pending: bool,
    pub backup_available: bool,
    pub keys: Vec<String>,
    pub from_version: u32,
    pub to_version: u32,
    pub journal_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub remove: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_revision: String,
    pub from_version: u32,
    pub to_version: u32,
    pub changes: Vec<Change>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    key: String,
    before: Option<String>,
    after: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    id: String,
    namespace: String,
    from_version: u32,
    to_version: u32,
    before_revision: String,
    before_explicit: bool,
    owner: String,
    reserved_bytes: u64,
    reserved_keys: usize,
    items: Vec<Item>,
}

fn metadata(base: &Path, ns: &Path) -> PathBuf {
    base.join(".storage-migrations")
        .join(ns.file_name().unwrap())
}
pub(crate) fn namespace_revision_key(ns: &Path) -> String {
    hash(&format!(
        "namespace\0{}",
        ns.file_name().unwrap().to_string_lossy()
    ))
}
pub(super) fn ensure_not_pending(base: &Path, ns: &Path) -> Result<(), String> {
    let directory = metadata(base, ns);
    validate_directory(&base.join(".storage-migrations"))?;
    validate_directory(&directory)?;
    if file_size(&directory.join("pending.json"))?.is_some() {
        return Err("Plugin storage migration is pending; explicitly recover it before reading or writing data".into());
    }
    Ok(())
}
fn valid_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 100
        || key.starts_with("__host_")
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("Migration keys must be public storage keys (1-100 letters/digits/._-); host-owned keys are forbidden".into());
    }
    Ok(())
}
fn selected(base: &Path, plugin: &str, workspace: &Path) -> Result<(PathBuf, PathBuf), String> {
    let canonical = namespace(base, plugin, workspace)?;
    let populated = candidates(base, plugin, workspace)?
        .into_iter()
        .filter_map(|path| match has_values(&path) {
            Ok(true) => Some(Ok(path)),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if populated.len() > 1 {
        return Err(
            "Conflicting storage identities; preserve data for explicit identity recovery".into(),
        );
    }
    Ok((
        canonical.clone(),
        populated.into_iter().next().unwrap_or(canonical),
    ))
}
fn bounded_bytes(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    if file_size(path)?.is_none() {
        return Ok(None);
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err("Migration data exceeds bounded read budget".into());
    }
    Ok(Some(bytes))
}
fn raw(path: &Path) -> Result<Option<String>, String> {
    bounded_bytes(path, MAX_VALUE_BYTES)?
        .map(|bytes| {
            let value = String::from_utf8(bytes).map_err(|_| "Stored value is not UTF-8")?;
            serde_json::from_str::<Value>(&value)
                .map_err(|_| "Stored value is not valid JSON; preserve it for recovery")?;
            Ok(value)
        })
        .transpose()
}
fn schema(directory: &Path) -> Result<u32, String> {
    match bounded_bytes(&directory.join("schema.json"), 128)? {
        None => Ok(0),
        Some(bytes) => {
            let version: u32 =
                serde_json::from_slice(&bytes).map_err(|_| "Damaged storage schema version")?;
            if version > MAX_SCHEMA_VERSION {
                return Err("Unsupported storage schema version".into());
            }
            Ok(version)
        }
    }
}
fn status_locked(base: &Path, ns: &Path, target: u32) -> Result<Status, String> {
    if target > MAX_SCHEMA_VERSION {
        return Err("Unsupported target storage schema version".into());
    }
    let directory = metadata(base, ns);
    validate_directory(&base.join(".storage-migrations"))?;
    validate_directory(&directory)?;
    let current = schema(&directory)?;
    let writer = crate::storage_revision::Revisions::load(base)?.token(&namespace_revision_key(ns));
    Ok(Status {
        current_version: current,
        target_version: target,
        revision: hash(&format!(
            "migration-v1\0{}\0{current}\0{writer}",
            ns.file_name().unwrap().to_string_lossy()
        )),
        pending: file_size(&directory.join("pending.json"))?.is_some(),
        backup_available: file_size(&directory.join("backup.json"))?.is_some(),
        migration_required: current != target,
    })
}
/// No metadata/directory allocation for absent storage. Existing stores only take
/// the shared OS lock; status never initiates migration or runs plugin code.
pub fn status(base: &Path, plugin: &str, workspace: &Path, target: u32) -> Result<Status, String> {
    let ns = namespace(base, plugin, workspace)?;
    if !validate_directory(base)? {
        return status_locked(base, &ns, target);
    }
    let _guard = lock(base)?;
    status_locked(base, &ns, target)
}
/// Host-facing write admission when a manifest declares a storage schema. The
/// host may still expose read/snapshot/export while writes require migration.
pub fn require_schema(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    target: u32,
) -> Result<(), String> {
    if target == 0 {
        return Err("Declared storage schema version must be positive".into());
    }
    let status = status(base, plugin, workspace, target)?;
    if status.pending {
        return Err("Storage has an interrupted migration; recover it explicitly".into());
    }
    if status.migration_required {
        return Err(format!(
            "Storage schema {} differs from declared {}; explicit migration is required before writes",
            status.current_version, target
        ));
    }
    Ok(())
}
/// Caller holds storage's global OS lock for the subsequent write as well.
pub(super) fn require_schema_locked(base: &Path, ns: &Path, target: u32) -> Result<(), String> {
    if target == 0 {
        return Err("Declared storage schema version must be positive".into());
    }
    let state = status_locked(base, ns, target)?;
    if state.pending {
        return Err("Storage has an interrupted migration; recover it explicitly".into());
    }
    if state.migration_required {
        return Err(format!(
            "Storage schema {} differs from declared {}; explicit migration is required before writes",
            state.current_version, target
        ));
    }
    Ok(())
}
pub fn snapshot(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    target: u32,
    keys: &[String],
) -> Result<Snapshot, String> {
    if keys.len() > MAX_KEYS {
        return Err("Migration snapshot exceeds 64 keys".into());
    }
    let mut unique = BTreeSet::new();
    for key in keys {
        valid_key(key)?;
        if !unique.insert(key) {
            return Err("Duplicate migration key".into());
        }
    }
    let _guard = if validate_directory(base)? {
        Some(lock(base)?)
    } else {
        None
    };
    let (ns, root) = selected(base, plugin, workspace)?;
    let state = status_locked(base, &ns, target)?;
    if state.pending {
        return Err("Recover pending migration before taking a data snapshot".into());
    }
    let revisions = crate::storage_revision::Revisions::load(base)?;
    let mut values = BTreeMap::new();
    let mut total = 0;
    for key in keys {
        let previous = raw(&root.join(format!("{}.json", hash(key))))?;
        total += previous
            .as_ref()
            .map(|value| value.len() as u64)
            .unwrap_or(0);
        if total > MAX_NAMESPACE_BYTES {
            return Err("Migration snapshot exceeds 4 MiB".into());
        }
        let value = previous
            .as_ref()
            .map(|text| serde_json::from_str(text).unwrap())
            .unwrap_or(Value::Null);
        values.insert(
            key.clone(),
            StoredValue {
                exists: previous.is_some(),
                value,
                revision: revisions.token(&hash(&format!(
                    "{}\0{key}",
                    ns.file_name().unwrap().to_string_lossy()
                ))),
            },
        );
    }
    Ok(Snapshot {
        status: state,
        values,
    })
}
fn backup_budget(base: &Path, new_bytes: u64, new_directory: &Path) -> Result<(), String> {
    let root = base.join(".storage-migrations");
    if !validate_directory(&root)? {
        return Ok(());
    }
    let mut namespaces = 0;
    let mut backups = 0;
    let mut total = new_bytes;
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())? {
        namespaces += 1;
        if namespaces > MAX_NAMESPACES {
            return Err("Storage schema metadata namespace limit reached".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        validate_directory(&entry.path())?;
        for name in ["backup.json", "pending.json"] {
            if let Some(bytes) = file_size(&entry.path().join(name))? {
                backups += 1;
                total = total.saturating_add(bytes);
            }
        }
    }
    if !new_directory.exists() && namespaces >= MAX_NAMESPACES {
        return Err("Storage schema metadata namespace limit reached".into());
    }
    if backups >= MAX_BACKUPS || total > MAX_TOTAL_BACKUP_BYTES {
        return Err("Migration backup budget reached (8 journals / 64 MiB); explicitly release an obsolete backup before another migration".into());
    }
    Ok(())
}
fn write_schema(directory: &Path, version: u32) -> Result<(), String> {
    poem_config::private_file::write_atomic(
        &directory.join("schema.json"),
        &serde_json::to_vec(&version).unwrap(),
    )
    .map_err(|e| e.to_string())
}
fn write_value(root: &Path, key: &str, value: &Option<String>) -> Result<(), String> {
    let path = root.join(format!("{}.json", hash(key)));
    match value {
        Some(text) => {
            std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
            poem_config::private_file::write_atomic(&path, text.as_bytes())
                .map_err(|e| e.to_string())
        }
        None => {
            if file_size(&path)?.is_some() {
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }
}
/// The trusted host MUST require a dedicated migration permission and approve
/// this exact request before authorizing. The callback may deny but cannot change
/// the request. Authorization precedes locking; the revision is rechecked later.
pub fn commit(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    request: &Request,
    authorize: impl FnOnce(&Request) -> Result<(), String>,
) -> Result<Status, String> {
    if request.changes.len() > MAX_KEYS
        || request.to_version == 0
        || request.to_version > MAX_SCHEMA_VERSION
        || request.to_version <= request.from_version
    {
        return Err("Migration requires a higher schema version and at most 64 public keys".into());
    }
    if request.expected_revision.len() != 64
        || !request
            .expected_revision
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid migration revision".into());
    }
    let mut keys = BTreeSet::new();
    for change in &request.changes {
        valid_key(&change.key)?;
        if !keys.insert(&change.key) {
            return Err("Duplicate migration key".into());
        }
    }
    authorize(request)?;
    let _guard = lock(base)?;
    let (ns, mut root) = selected(base, plugin, workspace)?;
    ensure_not_pending(base, &ns)?;
    let state = status_locked(base, &ns, request.to_version)?;
    if state.revision != request.expected_revision || state.current_version != request.from_version
    {
        return Err(
            "Storage schema migration conflict; refresh the snapshot before retrying".into(),
        );
    }
    let directory = metadata(base, &ns);
    if state.backup_available {
        return Err(
            "A previous migration backup exists; explicitly release it before replacing it".into(),
        );
    }
    let mut items = vec![];
    let mut old_total = 0;
    let mut next_total = 0;
    let mut key_delta: i64 = 0;
    for change in &request.changes {
        let before = raw(&root.join(format!("{}.json", hash(&change.key))))?;
        let after = if change.remove {
            None
        } else {
            Some(serde_json::to_string(&change.value).map_err(|e| e.to_string())?)
        };
        if after
            .as_ref()
            .is_some_and(|value| value.len() as u64 > MAX_VALUE_BYTES)
        {
            return Err("Migration value exceeds 1 MiB".into());
        }
        old_total += before.as_ref().map(|s| s.len() as u64).unwrap_or(0);
        next_total += after.as_ref().map(|s| s.len() as u64).unwrap_or(0);
        key_delta += i64::from(after.is_some()) - i64::from(before.is_some());
        items.push(Item {
            key: change.key.clone(),
            before,
            after,
        });
    }
    if old_total > MAX_NAMESPACE_BYTES || next_total > MAX_NAMESPACE_BYTES {
        return Err("Migration changed data exceeds 4 MiB backup/value budget".into());
    }
    let all = inventory(base)?;
    let local = all.get(&root);
    let local_bytes = local.map(|u| u.bytes).unwrap_or(0);
    let local_keys = local.map(|u| u.keys).unwrap_or(0) as i64;
    let final_bytes = local_bytes
        .saturating_sub(old_total)
        .saturating_add(next_total);
    let final_keys = local_keys + key_delta;
    let total = all.values().map(|u| u.bytes).sum::<u64>();
    if final_bytes > MAX_NAMESPACE_BYTES
        || final_keys > MAX_KEYS as i64
        || total.saturating_sub(old_total).saturating_add(next_total) > MAX_GLOBAL_BYTES
        || all.len() + usize::from(local_keys == 0 && final_keys > 0) > MAX_NAMESPACES
    {
        return Err("Migration exceeds namespace/global storage budget".into());
    }
    // Canonical adoption is an existing storage identity operation; no data merge.
    if root != ns {
        if validate_directory(&ns)? {
            std::fs::remove_dir(&ns).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&root, &ns).map_err(|e| e.to_string())?;
        root = ns.clone();
    }
    let before_revisions = crate::storage_revision::Revisions::load(base)?;
    let journal = Journal {
        version: 1,
        id: uuid::Uuid::new_v4().to_string(),
        namespace: ns.file_name().unwrap().to_string_lossy().into(),
        from_version: request.from_version,
        to_version: request.to_version,
        before_revision: before_revisions.token(&namespace_revision_key(&ns)),
        before_explicit: before_revisions
            .explicit_token(&namespace_revision_key(&ns))
            .is_some(),
        owner: uuid::Uuid::new_v4().to_string(),
        reserved_bytes: local_bytes.max(final_bytes),
        reserved_keys: (local_keys as usize).max(final_keys as usize),
        items,
    };
    let bytes = serde_json::to_vec(&journal).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BACKUP_BYTES {
        return Err("Migration journal exceeds 20 MiB".into());
    }
    backup_budget(base, bytes.len() as u64, &directory)?;
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    poem_config::private_file::write_atomic(&directory.join("pending.json"), &bytes)
        .map_err(|e| e.to_string())?;
    let mut revisions = crate::storage_revision::Revisions::load(base)?;
    revisions.publish(base, namespace_revision_key(&ns), journal.owner.clone())?;
    for item in &journal.items {
        revisions.advance(base, hash(&format!("{}\0{}", journal.namespace, item.key)))?;
        write_value(&root, &item.key, &item.after)?;
    }
    write_schema(&directory, request.to_version)?;
    std::fs::rename(
        directory.join("pending.json"),
        directory.join("backup.json"),
    )
    .map_err(|e| e.to_string())?;
    status_locked(base, &ns, request.to_version)
}
fn journal(directory: &Path, ns: &Path) -> Result<Journal, String> {
    read_journal(directory, ns, "pending.json")
}
fn read_journal(directory: &Path, ns: &Path, name: &str) -> Result<Journal, String> {
    let bytes =
        bounded_bytes(&directory.join(name), MAX_BACKUP_BYTES)?.ok_or("No pending migration")?;
    let journal: Journal = serde_json::from_slice(&bytes)
        .map_err(|_| "Damaged migration journal; preserve files for explicit repair")?;
    if journal.version != 1
        || journal.namespace != ns.file_name().unwrap().to_string_lossy()
        || uuid::Uuid::parse_str(&journal.id).is_err()
        || uuid::Uuid::parse_str(&journal.owner).is_err()
        || !crate::storage_revision::valid_token(&journal.before_revision)
        || journal.items.len() > MAX_KEYS
        || journal.to_version <= journal.from_version
        || journal.to_version > MAX_SCHEMA_VERSION
        || journal.reserved_bytes > MAX_NAMESPACE_BYTES * 2
        || journal.reserved_keys > MAX_KEYS * 2
    {
        return Err("Invalid migration journal; preserve files".into());
    }
    let mut keys = BTreeSet::new();
    let mut before = 0;
    let mut after = 0;
    for item in &journal.items {
        valid_key(&item.key)?;
        if !keys.insert(&item.key) {
            return Err("Duplicate migration journal key".into());
        }
        for value in [&item.before, &item.after].into_iter().flatten() {
            if value.len() as u64 > MAX_VALUE_BYTES || serde_json::from_str::<Value>(value).is_err()
            {
                return Err("Invalid migration journal value".into());
            }
        }
        before += item.before.as_ref().map(|s| s.len() as u64).unwrap_or(0);
        after += item.after.as_ref().map(|s| s.len() as u64).unwrap_or(0);
    }
    if before > MAX_NAMESPACE_BYTES
        || after > MAX_NAMESPACE_BYTES
        || journal.reserved_bytes < before.max(after)
    {
        return Err("Migration journal values exceed namespace budget".into());
    }
    Ok(journal)
}
fn preview_locked(base: &Path, ns: &Path) -> Result<Preview, String> {
    let state = status_locked(base, ns, 0)?;
    let saved = if state.pending {
        Some(journal(&metadata(base, ns), ns)?)
    } else if state.backup_available {
        Some(read_journal(&metadata(base, ns), ns, "backup.json")?)
    } else {
        None
    };
    Ok(Preview {
        revision: state.revision,
        pending: state.pending,
        backup_available: state.backup_available,
        keys: saved
            .as_ref()
            .map(|journal| journal.items.iter().map(|item| item.key.clone()).collect())
            .unwrap_or_default(),
        from_version: saved
            .as_ref()
            .map(|journal| journal.from_version)
            .unwrap_or(state.current_version),
        to_version: saved
            .as_ref()
            .map(|journal| journal.to_version)
            .unwrap_or(state.current_version),
        journal_id: saved.map(|journal| journal.id),
    })
}
/// Metadata-only permission context. Values never cross this boundary.
pub fn preview(base: &Path, plugin: &str, workspace: &Path) -> Result<Preview, String> {
    let ns = namespace(base, plugin, workspace)?;
    let _guard = if validate_directory(base)? {
        Some(lock(base)?)
    } else {
        None
    };
    preview_locked(base, &ns)
}
/// Only pending transactions pin writer tokens; retained backups do not prevent
/// normal revision metadata reclamation. Caller already holds the storage lock.
pub(crate) fn protected_namespace_revision_keys(base: &Path) -> Result<BTreeSet<String>, String> {
    let root = base.join(".storage-migrations");
    if !validate_directory(&root)? {
        return Ok(BTreeSet::new());
    }
    let mut protected = BTreeSet::new();
    for (index, entry) in std::fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= MAX_NAMESPACES {
            return Err("Storage migration metadata scan budget exceeded".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() != 64 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Invalid migration namespace identity".into());
        }
        validate_directory(&entry.path())?;
        if file_size(&entry.path().join("pending.json"))?.is_some() {
            protected.insert(namespace_revision_key(&base.join(name.as_ref())));
        }
        if protected.len() > MAX_BACKUPS {
            return Err("Too many pending storage migrations".into());
        }
    }
    Ok(protected)
}
/// Explicit rollback of an interrupted migration. New writers or unexpected
/// current data cause a conflict; neither journal nor user values are discarded.
pub fn recover(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    authorize: impl FnOnce(&Preview) -> Result<(), String>,
) -> Result<Status, String> {
    let _guard = lock(base)?;
    let (ns, root) = selected(base, plugin, workspace)?;
    let directory = metadata(base, &ns);
    let pending = journal(&directory, &ns)?;
    authorize(&preview_locked(base, &ns)?)?;
    rollback_locked(base, &ns, &root, &directory, &pending)
}
/// Both an interrupted upgrade and an explicitly authorized backup restore use
/// the exact same pending protocol. Caller holds the shared storage OS lock.
fn rollback_locked(
    base: &Path,
    ns: &Path,
    root: &Path,
    directory: &Path,
    pending: &Journal,
) -> Result<Status, String> {
    let mut revisions = crate::storage_revision::Revisions::load(base)?;
    let current = revisions.token(&namespace_revision_key(&ns));
    let unapplied = current == pending.before_revision
        || !pending.before_explicit
            && revisions
                .explicit_token(&namespace_revision_key(&ns))
                .is_none();
    if current != pending.owner && !unapplied {
        return Err("Migration recovery conflicts with another storage writer; preserve all data and journal".into());
    }
    if file_size(&directory.join("backup.json"))?.is_some() {
        return Err("Recovery backup destination already exists; preserve both journals".into());
    }
    for item in &pending.items {
        let actual = raw(&root.join(format!("{}.json", hash(&item.key))))?;
        if actual != item.before && (unapplied || actual != item.after) {
            return Err("Migration recovery found unexpected data; preserve values and journal for explicit resolution".into());
        }
    }
    let current_schema = schema(&directory)?;
    if current_schema != pending.from_version && (unapplied || current_schema != pending.to_version)
    {
        return Err("Migration recovery schema conflict; preserve metadata".into());
    }
    // Keep the same owned namespace token through repeated recovery attempts.
    revisions.publish(base, namespace_revision_key(&ns), pending.owner.clone())?;
    for item in &pending.items {
        revisions.advance(base, hash(&format!("{}\0{}", pending.namespace, item.key)))?;
        write_value(&root, &item.key, &item.before)?;
    }
    write_schema(&directory, pending.from_version)?;
    std::fs::rename(
        directory.join("pending.json"),
        directory.join("backup.json"),
    )
    .map_err(|e| e.to_string())?;
    status_locked(base, &ns, pending.from_version)
}
/// Explicitly restore a successful migration's retained backup. Any subsequent
/// namespace write, even a same-value write or host contribution, rejects this
/// operation. Authorization must cover downgrade, affected keys and retention.
pub fn restore_backup(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    expected_revision: &str,
    authorize: impl FnOnce(&Preview) -> Result<(), String>,
) -> Result<Status, String> {
    let _guard = lock(base)?;
    let (ns, root) = selected(base, plugin, workspace)?;
    ensure_not_pending(base, &ns)?;
    let directory = metadata(base, &ns);
    let approved = preview_locked(base, &ns)?;
    if approved.revision != expected_revision {
        return Err("Storage changed; inspect the retained backup again before restoring".into());
    }
    let backup = read_journal(&directory, &ns, "backup.json")?;
    let revisions = crate::storage_revision::Revisions::load(base)?;
    if revisions.explicit_token(&namespace_revision_key(&ns)) != Some(backup.owner.as_str()) {
        return Err("Backup restore conflicts with a newer storage writer or reclaimed writer history; current data and backup were preserved".into());
    }
    if schema(&directory)? != backup.to_version {
        return Err(
            "Backup no longer matches the current schema; values and backup were preserved".into(),
        );
    }
    let mut before_bytes = 0;
    let mut after_bytes = 0;
    let mut key_delta: i64 = 0;
    for item in &backup.items {
        if raw(&root.join(format!("{}.json", hash(&item.key))))? != item.after {
            return Err("Backup restore found data changed after migration; values and backup were preserved".into());
        }
        before_bytes += item
            .before
            .as_ref()
            .map(|value| value.len() as u64)
            .unwrap_or(0);
        after_bytes += item
            .after
            .as_ref()
            .map(|value| value.len() as u64)
            .unwrap_or(0);
        key_delta += i64::from(item.before.is_some()) - i64::from(item.after.is_some());
    }
    let all = inventory(base)?;
    let local = all.get(&root);
    let local_bytes = local.map(|usage| usage.bytes).unwrap_or(0);
    let local_keys = local.map(|usage| usage.keys).unwrap_or(0) as i64;
    let final_bytes = local_bytes
        .saturating_sub(after_bytes)
        .saturating_add(before_bytes);
    let final_keys = local_keys + key_delta;
    let total = all.values().map(|usage| usage.bytes).sum::<u64>();
    if final_bytes > MAX_NAMESPACE_BYTES
        || final_keys > MAX_KEYS as i64
        || total
            .saturating_sub(after_bytes)
            .saturating_add(before_bytes)
            > MAX_GLOBAL_BYTES
        || all.len() + usize::from(local_keys == 0 && final_keys > 0) > MAX_NAMESPACES
    {
        return Err("Backup restore exceeds current storage capacity; preserve/export the backup and free space before retrying".into());
    }
    // Do not overwrite or discard the only recovery copy. The rename preserves
    // its bounded reservation and pins its writer token before the first change.
    authorize(&approved)?;
    std::fs::rename(
        directory.join("backup.json"),
        directory.join("pending.json"),
    )
    .map_err(|error| error.to_string())?;
    rollback_locked(base, &ns, &root, &directory, &backup)
}
/// Inventory reserves both rollback and completion capacity while a transaction
/// is pending, so unrelated writers cannot consume space needed by recovery.
pub(super) fn pending_reservations(base: &Path) -> Result<BTreeMap<PathBuf, (u64, usize)>, String> {
    let root = base.join(".storage-migrations");
    if !validate_directory(&root)? {
        return Ok(BTreeMap::new());
    }
    let mut result = BTreeMap::new();
    for (index, entry) in std::fs::read_dir(root)
        .map_err(|error| error.to_string())?
        .enumerate()
    {
        if index >= MAX_NAMESPACES {
            return Err("Storage migration reservation scan budget exceeded".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() != 64 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Invalid migration reservation identity".into());
        }
        validate_directory(&entry.path())?;
        if file_size(&entry.path().join("pending.json"))?.is_some() {
            let ns = base.join(name.as_ref());
            let journal = journal(&entry.path(), &ns)?;
            result.insert(ns, (journal.reserved_bytes, journal.reserved_keys));
            if result.len() > MAX_BACKUPS {
                return Err("Too many pending migration reservations".into());
            }
        }
    }
    Ok(result)
}
/// Explicitly releases the retained recovery copy, never the live business data.
pub fn release_backup(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    expected_revision: &str,
    authorize: impl FnOnce(&Preview) -> Result<(), String>,
) -> Result<(), String> {
    let _guard = lock(base)?;
    let ns = namespace(base, plugin, workspace)?;
    ensure_not_pending(base, &ns)?;
    let state = status_locked(base, &ns, 0)?;
    if state.revision != expected_revision {
        return Err("Storage changed; inspect the backup before releasing it".into());
    }
    authorize(&preview_locked(base, &ns)?)?;
    let path = metadata(base, &ns).join("backup.json");
    if file_size(&path)?.is_some() {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_restore_reserves_capacity_even_without_a_live_namespace_directory() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        execute(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":1}),
        )
        .unwrap();
        let request = Request {
            expected_revision: status(&base, "app", workspace, 1).unwrap().revision,
            from_version: 0,
            to_version: 1,
            changes: vec![Change {
                key: "draft".into(),
                value: Value::Null,
                remove: true,
            }],
        };
        commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
        let ns = namespace(&base, "app", workspace).unwrap();
        let directory = metadata(&base, &ns);
        std::fs::rename(
            directory.join("backup.json"),
            directory.join("pending.json"),
        )
        .unwrap();
        std::fs::remove_dir(&ns).unwrap();
        {
            let _guard = lock(&base).unwrap();
            let reserved = inventory(&base).unwrap();
            assert_eq!(reserved[&ns].keys, 1);
            assert_eq!(reserved[&ns].bytes, 1);
        }
        recover(&base, "app", workspace, |_| Ok(())).unwrap();
        assert_eq!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap(),
            json!(1)
        );
    }
    #[test]
    fn successful_backup_restore_is_explicit_retained_and_schema_gated() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        execute(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":{"old":true}}),
        )
        .unwrap();
        execute(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"__host_pages","value":["keep"]}),
        )
        .unwrap();
        let request = Request {
            expected_revision: status(&base, "app", workspace, 1).unwrap().revision,
            from_version: 0,
            to_version: 1,
            changes: vec![
                Change {
                    key: "draft".into(),
                    value: json!({"new":true}),
                    remove: false,
                },
                Change {
                    key: "added".into(),
                    value: json!(1),
                    remove: false,
                },
            ],
        };
        commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
        let approved = preview(&base, "app", workspace).unwrap();
        assert!(
            restore_backup(&base, "app", workspace, &approved.revision, |_| Err(
                "not authorized".into()
            ))
            .is_err()
        );
        assert!(preview(&base, "app", workspace).unwrap().backup_available);
        let restored = restore_backup(&base, "app", workspace, &approved.revision, |actual| {
            if actual == &approved {
                Ok(())
            } else {
                Err("preview changed".into())
            }
        })
        .unwrap();
        assert_eq!(restored.current_version, 0);
        assert!(restored.backup_available);
        assert!(!restored.pending);
        assert_eq!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap(),
            json!({"old":true})
        );
        assert_eq!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"added"})
            )
            .unwrap(),
            Value::Null
        );
        assert_eq!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"__host_pages"})
            )
            .unwrap(),
            json!(["keep"])
        );
        assert!(
            execute_with_schema(
                &base,
                "app",
                workspace,
                "storage.set",
                &json!({"key":"draft","value":"old plugin cannot write the downgraded schema"}),
                1
            )
            .is_err()
        );
    }
    #[test]
    fn backup_restore_refuses_later_public_or_host_owned_writers_and_manual_conflicts() {
        for key in ["draft", "__host_pages", "manual"] {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().join("data");
            let workspace = temp.path();
            let request = Request {
                expected_revision: status(&base, "app", workspace, 1).unwrap().revision,
                from_version: 0,
                to_version: 1,
                changes: vec![Change {
                    key: "draft".into(),
                    value: json!(1),
                    remove: false,
                }],
            };
            commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
            if key == "manual" {
                let ns = namespace(&base, "app", workspace).unwrap();
                write_value(&ns, "draft", &Some("2".into())).unwrap();
            } else {
                execute(
                    &base,
                    "app",
                    workspace,
                    "storage.set",
                    &json!({"key":key,"value":1}),
                )
                .unwrap();
            }
            // Even using the latest preview cannot authorize overwriting later data.
            let approved = preview(&base, "app", workspace).unwrap();
            assert!(
                restore_backup(&base, "app", workspace, &approved.revision, |_| Ok(())).is_err()
            );
            let retained = preview(&base, "app", workspace).unwrap();
            assert!(retained.backup_available);
            assert!(!retained.pending);
            assert_eq!(
                execute(
                    &base,
                    "app",
                    workspace,
                    "storage.get",
                    &json!({"key":"draft"})
                )
                .unwrap(),
                if key == "manual" { json!(2) } else { json!(1) }
            );
        }
    }
    #[test]
    fn empty_namespace_migration_revisions_bind_workspace_and_plugin_identity() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let first = status(&base, "app", &a, 1).unwrap();
        let second = status(&base, "app", &b, 1).unwrap();
        let other = status(&base, "other", &a, 1).unwrap();
        assert_ne!(first.revision, second.revision);
        assert_ne!(first.revision, other.revision);
        let request = Request {
            expected_revision: first.revision,
            from_version: 0,
            to_version: 1,
            changes: vec![Change {
                key: "draft".into(),
                value: json!("must not write to b"),
                remove: false,
            }],
        };
        assert!(
            commit(&base, "app", &b, &request, |_| Ok(()))
                .unwrap_err()
                .contains("conflict")
        );
        assert_eq!(status(&base, "app", &b, 1).unwrap().current_version, 0);
        assert_eq!(
            execute(&base, "app", &b, "storage.get", &json!({"key":"draft"})).unwrap(),
            Value::Null
        );
        assert!(!metadata(&base, &namespace(&base, "app", &b).unwrap()).exists());
    }
    #[test]
    fn public_write_admission_checks_schema_inside_the_mutation_lock() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        let request = Request {
            expected_revision: status(&base, "app", workspace, 1).unwrap().revision,
            from_version: 0,
            to_version: 1,
            changes: vec![],
        };
        commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
        execute_with_schema(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":1}),
            1,
        )
        .unwrap();
        assert!(
            execute_with_schema(
                &base,
                "app",
                workspace,
                "storage.set",
                &json!({"key":"draft","value":2}),
                2
            )
            .is_err()
        );
        assert!(
            execute_with_schema(
                &base,
                "app",
                workspace,
                "storage.remove",
                &json!({"key":"absent"}),
                2
            )
            .is_err()
        );
        assert_eq!(
            execute_with_schema(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"draft"}),
                2
            )
            .unwrap(),
            json!(1)
        );
        // Host contributions use the ungated entry while still sharing the pending gate.
        execute(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"__host_pages","value":[]}),
        )
        .unwrap();
    }
    #[test]
    fn explicit_migration_uses_cas_preserves_backup_and_recovers_under_the_shared_gate() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        assert_eq!(
            status(&base, "app", workspace, 1).unwrap().current_version,
            0
        );
        assert!(!base.exists());
        execute(
            &base,
            "app",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":{"old":true}}),
        )
        .unwrap();
        let view = snapshot(&base, "app", workspace, 1, &["draft".into()]).unwrap();
        let request = Request {
            expected_revision: view.status.revision,
            from_version: 0,
            to_version: 1,
            changes: vec![Change {
                key: "draft".into(),
                value: json!({"new":true}),
                remove: false,
            }],
        };
        assert!(
            commit(&base, "app", workspace, &request, |_| Err(
                "not authorized".into()
            ))
            .is_err()
        );
        let done = commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
        assert!(done.backup_available);
        assert_eq!(done.current_version, 1);
        assert!(commit(&base, "app", workspace, &request, |_| Ok(())).is_err());
        let ns = namespace(&base, "app", workspace).unwrap();
        let directory = metadata(&base, &ns);
        std::fs::rename(
            directory.join("backup.json"),
            directory.join("pending.json"),
        )
        .unwrap();
        assert!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"missing"})
            )
            .is_err()
        );
        assert!(
            execute(
                &base,
                "app",
                workspace,
                "storage.set",
                &json!({"key":"new","value":1})
            )
            .is_err()
        );
        let restored = recover(&base, "app", workspace, |_| Ok(())).unwrap();
        assert_eq!(restored.current_version, 0);
        assert!(restored.backup_available);
        assert_eq!(
            execute(
                &base,
                "app",
                workspace,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap(),
            json!({"old":true})
        );
    }
    #[test]
    fn another_writer_token_prevents_rollback_and_keeps_the_journal() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        let view = status(&base, "app", workspace, 1).unwrap();
        let request = Request {
            expected_revision: view.revision,
            from_version: 0,
            to_version: 1,
            changes: vec![Change {
                key: "draft".into(),
                value: json!(1),
                remove: false,
            }],
        };
        commit(&base, "app", workspace, &request, |_| Ok(())).unwrap();
        let ns = namespace(&base, "app", workspace).unwrap();
        let directory = metadata(&base, &ns);
        std::fs::rename(
            directory.join("backup.json"),
            directory.join("pending.json"),
        )
        .unwrap();
        {
            let _guard = lock(&base).unwrap();
            crate::storage_revision::Revisions::load(&base)
                .unwrap()
                .advance(&base, namespace_revision_key(&ns))
                .unwrap();
        }
        assert!(
            recover(&base, "app", workspace, |_| Ok(()))
                .unwrap_err()
                .contains("another storage writer")
        );
        assert!(directory.join("pending.json").exists());
        assert_eq!(
            raw(&ns.join(format!("{}.json", hash("draft")))).unwrap(),
            Some("1".into())
        );
    }
}
