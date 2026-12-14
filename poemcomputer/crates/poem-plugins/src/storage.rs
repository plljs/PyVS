//! Host-owned JSON storage. Global quotas never evict business data.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};
#[path = "storage_migration.rs"]
pub mod migration;

pub const MAX_VALUE_BYTES: u64 = 1024 * 1024;
pub const MAX_NAMESPACE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_KEYS: usize = 64;
pub const MAX_GLOBAL_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_NAMESPACES: usize = 256;

pub fn limits() -> Value {
    json!({"maxValueBytes":MAX_VALUE_BYTES,"maxNamespaceBytes":MAX_NAMESPACE_BYTES,"maxKeys":MAX_KEYS,"maxGlobalBytes":MAX_GLOBAL_BYTES,"maxNamespaces":MAX_NAMESPACES,"quotaScope":"app_data","automaticBusinessDataEviction":false,"versionedReads":true,"compareAndSet":true,"maxRevisionMetadataBytes":1048576})
}
fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn namespace(base: &Path, plugin: &str, workspace: &Path) -> Result<PathBuf, String> {
    Ok(base.join(hash(&crate::identity::principal(workspace, plugin)?)))
}
fn legacy_namespace(base: &Path, plugin: &str, workspace: &Path) -> PathBuf {
    base.join(hash(&format!("{}\0{}", workspace.display(), plugin)))
}
fn candidates(base: &Path, plugin: &str, workspace: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = BTreeSet::from([crate::identity::workspace_key(workspace)?]);
    if workspace.is_absolute() {
        paths.insert(workspace.display().to_string());
    } else if validate_directory(&legacy_namespace(base, plugin, workspace))? {
        return Err("Legacy relative-workspace storage has ambiguous ownership; preserve it for explicit recovery".into());
    }
    if let Ok(canonical) = std::fs::canonicalize(workspace) {
        paths.insert(canonical.display().to_string());
    }
    if cfg!(windows) {
        for path in paths.clone() {
            let plain = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{rest}")
            } else {
                path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
            };
            for variant in [path, plain] {
                paths.insert(variant.to_lowercase());
                paths.insert(variant.replace('\\', "/"));
                paths.insert(variant);
            }
        }
    }
    Ok(paths
        .into_iter()
        .map(|path| base.join(hash(&format!("{path}\0{plugin}"))))
        .collect())
}
fn validate_directory(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(true),
        Ok(_) => Err("Plugin storage directory is unsafe".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
fn file_size(path: &Path) -> Result<Option<u64>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(Some(meta.len())),
        Ok(_) => Err("Plugin storage cannot contain non-regular values".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}
fn lock(base: &Path) -> Result<std::fs::File, String> {
    validate_directory(base)?;
    crate::persistence::exclusive_lock(&base.join(".storage.lock"))
}
#[derive(Default)]
struct Usage {
    keys: usize,
    bytes: u64,
}
fn usage(root: &Path) -> Result<Usage, String> {
    if !validate_directory(root)? {
        return Ok(Usage::default());
    }
    let mut usage = Usage::default();
    for (index, entry) in std::fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= 1024 {
            return Err(
                "Plugin storage directory exceeds scan budget; remove known values to recover"
                    .into(),
            );
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let size = file_size(&entry.path())?
            .ok_or("Plugin storage value disappeared during inspection")?;
        if name.len() == 69
            && name.ends_with(".json")
            && name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
        {
            usage.keys += 1;
            usage.bytes = usage.bytes.saturating_add(size);
        } else if (name.starts_with(".private-") && name.ends_with(".tmp"))
            || (name.len() == 74
                && name.starts_with('.')
                && name.ends_with(".json.tmp")
                && name.as_bytes()[1..65].iter().all(u8::is_ascii_hexdigit))
        {
            // All modern writes hold the root lock, so these are interrupted
            // atomic writes, not active writers. Never remove lock files.
            std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        } else {
            return Err("Unexpected file in plugin storage namespace".into());
        }
    }
    Ok(usage)
}
fn inventory(base: &Path) -> Result<BTreeMap<PathBuf, Usage>, String> {
    let mut result = BTreeMap::new();
    let reservations = migration::pending_reservations(base)?;
    for (index, entry) in std::fs::read_dir(base)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= 4096 {
            return Err("Plugin storage namespace scan budget exceeded".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let mut used = usage(&entry.path())?;
        let (reserved_bytes, reserved_keys) =
            reservations.get(&entry.path()).copied().unwrap_or_default();
        used.bytes = used.bytes.max(reserved_bytes);
        used.keys = used.keys.max(reserved_keys);
        if used.keys == 0 {
            let _ = std::fs::remove_dir(entry.path());
        } else {
            result.insert(entry.path(), used);
        }
    }
    // A migration/restore may have removed every live key before crashing.
    // Preserve rollback capacity even if another inventory removed the empty
    // namespace directory, so reservations are not inferred only from live dirs.
    for (namespace, (bytes, keys)) in reservations {
        if keys > 0 {
            result.entry(namespace).or_insert(Usage { bytes, keys });
        }
    }
    Ok(result)
}
fn has_values(root: &Path) -> Result<bool, String> {
    if !validate_directory(root)? {
        return Ok(false);
    }
    for (index, entry) in std::fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= 1024 {
            return Err("Plugin storage namespace inspection budget exceeded".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() == 69
            && name.ends_with(".json")
            && name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
        {
            file_size(&entry.path())?;
            return Ok(true);
        }
    }
    Ok(false)
}
fn read(path: &Path) -> Result<Value, String> {
    if file_size(path)?.is_none() {
        return Ok(Value::Null);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_VALUE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_VALUE_BYTES {
        return Err("Stored value exceeds 1 MiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "Plugin storage value is damaged".into())
}

pub fn execute(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    execute_inner(base, plugin, workspace, method, params, None, &|| Ok(()))
}
/// Public plugin storage write admission and mutation share one OS lock. Reads
/// remain available for export/migration even when schema versions differ.
pub fn execute_with_schema(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    target: u32,
) -> Result<Value, String> {
    execute_inner(
        base,
        plugin,
        workspace,
        method,
        params,
        Some(target),
        &|| Ok(()),
    )
}
/// Host authorization is checked again under the OS storage lock, immediately
/// before revision/data mutation. A rejected check preserves business records.
pub fn execute_checked(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    schema_version: Option<u32>,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    execute_inner(
        base,
        plugin,
        workspace,
        method,
        params,
        schema_version,
        &check,
    )
}
fn execute_inner(
    base: &Path,
    plugin: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    schema_version: Option<u32>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<Value, String> {
    check()?;
    if !matches!(
        method,
        "storage.get"
            | "storage.set"
            | "storage.remove"
            | "storage.readVersioned"
            | "storage.compareAndSet"
    ) {
        return Err("Unknown storage method".into());
    }
    let key = params
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or("Missing storage key")?;
    if key.len() > 100
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("Storage key must use 1-100 letters, digits, '.', '_' or '-'".into());
    }
    let cas = method == "storage.compareAndSet";
    let remove =
        method == "storage.remove" || cas && params.get("remove") == Some(&Value::Bool(true));
    if cas
        && params
            .get("remove")
            .is_some_and(|value| !value.is_boolean())
    {
        return Err("remove must be a boolean".into());
    }
    let expected = if cas {
        let revision = params
            .get("expectedRevision")
            .and_then(Value::as_str)
            .ok_or("Missing expectedRevision")?;
        if !crate::storage_revision::valid_token(revision) {
            return Err("Invalid expectedRevision".into());
        }
        if remove && params.get("value").is_some() {
            return Err("Specify a value or remove=true, not both".into());
        }
        Some(revision)
    } else {
        None
    };
    let bytes = if method == "storage.set" || cas && !remove {
        let bytes = serde_json::to_vec(params.get("value").ok_or("Missing storage value")?)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_VALUE_BYTES {
            return Err("Plugin storage value exceeds 1 MiB".into());
        }
        Some(bytes)
    } else {
        None
    };
    let canonical = namespace(base, plugin, workspace)?;
    migration::ensure_not_pending(base, &canonical)?;
    let revision_key = hash(&format!(
        "{}\0{key}",
        canonical.file_name().unwrap().to_string_lossy()
    ));
    let candidates = candidates(base, plugin, workspace)?;
    let name = format!("{}.json", hash(key));
    validate_directory(base)?;
    let mut found = false;
    for root in &candidates {
        if validate_directory(root)? && file_size(&root.join(&name))?.is_some() {
            found = true;
        }
    }
    // Missing reads/removals linearize before a concurrent writer and allocate
    // neither a namespace nor a lock file, even across arbitrary workspaces.
    if !found {
        if method == "storage.get" || method == "storage.remove" && schema_version.is_none() {
            return Ok(Value::Null);
        }
        if method == "storage.readVersioned"
            && file_size(&crate::storage_revision::path(base))?.is_none()
        {
            return Ok(json!({"value":null,"exists":false,"revision":"initial"}));
        }
    }
    let _lock = lock(base)?;
    check()?;
    migration::ensure_not_pending(base, &canonical)?;
    if !matches!(method, "storage.get" | "storage.readVersioned")
        && let Some(target) = schema_version
    {
        migration::require_schema_locked(base, &canonical, target)?;
    }
    let mut populated = Vec::new();
    for root in candidates {
        if has_values(&root)? {
            populated.push(root);
        }
    }
    if populated.len() > 1 {
        return Err("Conflicting legacy and canonical plugin storage; preserve both and resolve before writing".into());
    }
    let mut root = populated.pop().unwrap_or_else(|| canonical.clone());
    let path = root.join(&name);
    if method == "storage.get" {
        return read(&path);
    }
    let mut revisions = crate::storage_revision::Revisions::load(base)?;
    let current_revision = revisions.token(&revision_key);
    let exists = file_size(&path)?.is_some();
    if method == "storage.readVersioned" {
        return Ok(json!({"value":read(&path)?,"exists":exists,"revision":current_revision}));
    }
    if expected.is_some_and(|expected| expected != current_revision) {
        return Ok(json!({"applied":false,"revision":current_revision,"exists":exists}));
    }
    if remove {
        check()?;
        if exists {
            revisions.advance(base, migration::namespace_revision_key(&canonical))?;
        }
        let next = if exists {
            revisions.advance(base, revision_key)?
        } else {
            current_revision
        };
        if exists {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&root);
        }
        return Ok(if cas {
            json!({"applied":true,"revision":next,"exists":false})
        } else {
            Value::Null
        });
    }
    let bytes = bytes.unwrap();
    let old = file_size(&path)?.unwrap_or(0);
    let replacing = file_size(&path)?.is_some();
    let inventory = inventory(base)?;
    let local = inventory.get(&root);
    let local_keys = local.map(|u| u.keys).unwrap_or(0);
    let local_bytes = local.map(|u| u.bytes).unwrap_or(0);
    let total = inventory
        .values()
        .fold(0u64, |total, u| total.saturating_add(u.bytes));
    let new_size = bytes.len() as u64;
    // Deletion and shrinking existing values remain possible when legacy data
    // is over budget. There is no automatic eviction of user content.
    let shrinking = replacing && new_size <= old;
    if !shrinking
        && (local_keys + usize::from(!replacing) > MAX_KEYS
            || local_bytes.saturating_sub(old).saturating_add(new_size) > MAX_NAMESPACE_BYTES)
    {
        return Err("Plugin storage quota exceeded (64 keys / 4 MiB)".into());
    }
    if !shrinking
        && (total.saturating_sub(old).saturating_add(new_size) > MAX_GLOBAL_BYTES
            || inventory.len() + usize::from(local_keys == 0) > MAX_NAMESPACES)
    {
        return Err("Global plugin storage quota exceeded (256 namespaces / 64 MiB); remove unused plugin data".into());
    }
    check()?;
    if root != canonical {
        // Atomic rename preserves legacy JSON values; never guess how to
        // merge two populated namespaces. Legacy lock inodes are retained.
        if validate_directory(&canonical)? {
            std::fs::remove_dir(&canonical).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&root, &canonical).map_err(|e| e.to_string())?;
        root = canonical.clone();
    }
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    revisions.advance(base, migration::namespace_revision_key(&canonical))?;
    let next = revisions.advance(base, revision_key)?;
    if let Err(error) = poem_config::private_file::write_atomic(&root.join(name), &bytes) {
        let _ = std::fs::remove_dir(&root);
        return Err(error.to_string());
    }
    Ok(if cas {
        json!({"applied":true,"revision":next,"exists":true})
    } else {
        Value::Null
    })
}

/// Called only by host session deletion, never by a public storage-key request.
pub fn remove_internal_key(base: &Path, key: &str) -> Result<(), String> {
    if !key.starts_with("__host_") {
        return Err("Expected an internal storage key".into());
    }
    if !validate_directory(base)? {
        return Ok(());
    }
    let _lock = lock(base)?;
    let name = format!("{}.json", hash(key));
    for (index, entry) in std::fs::read_dir(base)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= 4096 {
            return Err("Plugin storage namespace scan budget exceeded".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let namespace = entry.file_name();
        let namespace = namespace.to_string_lossy();
        if namespace.len() != 64 || !namespace.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        validate_directory(&entry.path())?;
        migration::ensure_not_pending(base, &entry.path())?;
        let path = entry.path().join(&name);
        if file_size(&path)?.is_some() {
            let mut revisions = crate::storage_revision::Revisions::load(base)?;
            revisions.advance(base, migration::namespace_revision_key(&entry.path()))?;
            revisions.advance(base, hash(&format!("{}\0{key}", namespace)))?;
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_storage_rejection_preserves_data_and_revision_at_commit() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path();
        let denied = execute_checked(
            &base,
            "owner",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":"never"}),
            None,
            || Err("permission revoked".into()),
        );
        assert!(denied.unwrap_err().contains("permission revoked"));
        assert!(!base.exists());
        execute(
            &base,
            "owner",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":"original"}),
        )
        .unwrap();
        let before = execute(
            &base,
            "owner",
            workspace,
            "storage.readVersioned",
            &json!({"key":"draft"}),
        )
        .unwrap();
        for (method, params) in [
            ("storage.set", json!({"key":"draft","value":"changed"})),
            ("storage.remove", json!({"key":"draft"})),
            (
                "storage.compareAndSet",
                json!({"key":"draft","value":"changed","expectedRevision":before["revision"]}),
            ),
            (
                "storage.compareAndSet",
                json!({"key":"draft","remove":true,"expectedRevision":before["revision"]}),
            ),
        ] {
            let calls = std::cell::Cell::new(0);
            let result = execute_checked(&base, "owner", workspace, method, &params, None, || {
                calls.set(calls.get() + 1);
                if calls.get() == 3 {
                    Err("permission expired at commit".into())
                } else {
                    Ok(())
                }
            });
            assert!(result.unwrap_err().contains("expired at commit"));
            assert_eq!(calls.get(), 3);
            assert_eq!(
                execute(
                    &base,
                    "owner",
                    workspace,
                    "storage.readVersioned",
                    &json!({"key":"draft"})
                )
                .unwrap(),
                before
            );
        }
    }
    #[test]
    fn checked_storage_rechecks_revocation_after_waiting_for_os_lock() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        };
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path().to_path_buf();
        execute(
            &base,
            "owner",
            &workspace,
            "storage.set",
            &json!({"key":"draft","value":"original"}),
        )
        .unwrap();
        let before = execute(
            &base,
            "owner",
            &workspace,
            "storage.readVersioned",
            &json!({"key":"draft"}),
        )
        .unwrap();
        let held = lock(&base).unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let (started, ready) = mpsc::channel();
        let worker_base = base.clone();
        let worker_workspace = workspace.clone();
        let permission = allowed.clone();
        let checked = calls.clone();
        let worker = std::thread::spawn(move || {
            execute_checked(
                &worker_base,
                "owner",
                &worker_workspace,
                "storage.set",
                &json!({"key":"draft","value":"changed"}),
                None,
                || {
                    let permitted = permission.load(Ordering::SeqCst);
                    if checked.fetch_add(1, Ordering::SeqCst) == 0 {
                        started.send(()).unwrap();
                    }
                    if permitted {
                        Ok(())
                    } else {
                        Err("permission revoked while waiting".into())
                    }
                },
            )
        });
        ready
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        allowed.store(false, Ordering::SeqCst);
        drop(held);
        assert!(
            worker
                .join()
                .unwrap()
                .unwrap_err()
                .contains("revoked while waiting")
        );
        assert!(calls.load(Ordering::SeqCst) >= 2);
        assert_eq!(
            execute(
                &base,
                "owner",
                &workspace,
                "storage.readVersioned",
                &json!({"key":"draft"})
            )
            .unwrap(),
            before
        );
    }
    #[test]
    fn versioned_storage_detects_same_value_and_delete_recreate_aba() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path();
        let run = |method: &str, params: Value| {
            execute(&base, "owner", workspace, method, &params).unwrap()
        };
        let initial = run("storage.readVersioned", json!({"key":"draft"}));
        assert!(!base.exists());
        assert_eq!(initial["exists"], false);
        let first = run(
            "storage.compareAndSet",
            json!({"key":"draft","expectedRevision":initial["revision"],"value":null}),
        );
        assert_eq!(first["applied"], true);
        let snapshot = run("storage.readVersioned", json!({"key":"draft"}));
        assert_eq!(snapshot["exists"], true);
        assert_eq!(snapshot["value"], Value::Null);
        run("storage.set", json!({"key":"draft","value":null}));
        let conflict = run(
            "storage.compareAndSet",
            json!({"key":"draft","expectedRevision":snapshot["revision"],"value":"stale"}),
        );
        assert_eq!(conflict["applied"], false);
        assert!(conflict.get("value").is_none());
        let before_remove = run("storage.readVersioned", json!({"key":"draft"}));
        run("storage.remove", json!({"key":"draft"}));
        assert_ne!(
            run("storage.readVersioned", json!({"key":"draft"}))["revision"],
            initial["revision"]
        );
        run("storage.set", json!({"key":"draft","value":null}));
        assert_eq!(
            run(
                "storage.compareAndSet",
                json!({"key":"draft","expectedRevision":before_remove["revision"],"remove":true})
            )["applied"],
            false
        );
        let latest = run("storage.readVersioned", json!({"key":"draft"}));
        assert_eq!(
            run(
                "storage.compareAndSet",
                json!({"key":"draft","expectedRevision":latest["revision"],"remove":true})
            )["applied"],
            true
        );
    }
    #[test]
    fn process_storage_cas_fixture() {
        let Some(root) = std::env::var_os("POEM_STORAGE_CAS_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let worker = std::env::var("POEM_STORAGE_CAS_WORKER").unwrap();
        let expected = std::env::var("POEM_STORAGE_CAS_REVISION").unwrap();
        let result = execute(
            &root.join("storage"),
            "owner",
            &root,
            "storage.compareAndSet",
            &json!({"key":"shared","expectedRevision":expected,"value":worker}),
        )
        .unwrap();
        std::fs::write(
            root.join(format!("cas-{worker}.json")),
            serde_json::to_vec(&result).unwrap(),
        )
        .unwrap();
    }
    #[test]
    fn independent_processes_compete_for_one_storage_revision() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = execute(
            &root.join("storage"),
            "owner",
            root,
            "storage.readVersioned",
            &json!({"key":"shared"}),
        )
        .unwrap();
        let workers = (0..4)
            .map(|worker| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "storage::tests::process_storage_cas_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_STORAGE_CAS_ROOT", root)
                    .env("POEM_STORAGE_CAS_WORKER", worker.to_string())
                    .env(
                        "POEM_STORAGE_CAS_REVISION",
                        first["revision"].as_str().unwrap(),
                    )
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        for mut worker in workers {
            assert!(worker.wait().unwrap().success());
        }
        assert_eq!(
            (0..4)
                .filter(|worker| {
                    let value: Value = serde_json::from_slice(
                        &std::fs::read(root.join(format!("cas-{worker}.json"))).unwrap(),
                    )
                    .unwrap();
                    value["applied"] == true
                })
                .count(),
            1
        );
    }
    fn call(
        base: &Path,
        plugin: &str,
        workspace: &Path,
        method: &str,
        key: &str,
        value: Value,
    ) -> Result<Value, String> {
        execute(
            base,
            plugin,
            workspace,
            method,
            &json!({"key":key,"value":value}),
        )
    }
    fn seed(base: &Path, plugin: &str, workspace: &Path, count: usize, size: u64) {
        let root = namespace(base, plugin, workspace).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..count {
            std::fs::File::create(root.join(format!("{}.json", hash(&format!("seed-{index}")))))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
    }
    #[test]
    fn absent_reads_removals_and_invalid_writes_never_allocate_namespaces() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        for index in 0..300 {
            for method in ["storage.get", "storage.remove"] {
                assert!(
                    call(
                        &base,
                        "owner",
                        &temp.path().join(format!("absent-{index}")),
                        method,
                        "missing",
                        Value::Null
                    )
                    .unwrap()
                    .is_null()
                );
            }
        }
        assert!(!base.exists());
        assert!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.set",
                "../bad",
                Value::Null
            )
            .is_err()
        );
        assert!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.set",
                "big",
                json!("x".repeat(MAX_VALUE_BYTES as usize))
            )
            .is_err()
        );
        assert!(!base.exists());
        call(
            &base,
            "owner",
            temp.path(),
            "storage.set",
            "draft",
            json!(7),
        )
        .unwrap();
        let before = std::fs::read_dir(&base).unwrap().count();
        for index in 0..300 {
            assert!(
                call(
                    &base,
                    "owner",
                    &temp.path().join(format!("unknown-{index}")),
                    "storage.get",
                    "draft",
                    Value::Null
                )
                .unwrap()
                .is_null()
            );
        }
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), before);
    }
    #[test]
    fn legacy_data_is_read_without_migration_and_atomically_adopted_on_write() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        let alias = workspace.join("../work");
        let legacy = legacy_namespace(&base, "owner", &alias);
        let canonical = namespace(&base, "owner", &workspace).unwrap();
        assert_ne!(legacy, canonical);
        std::fs::create_dir_all(&legacy).unwrap();
        let filename = format!("{}.json", hash("draft"));
        std::fs::write(legacy.join(&filename), b"7").unwrap();
        let old_lock = base.join(".locks").join(format!(
            "{}.lock",
            legacy.file_name().unwrap().to_str().unwrap()
        ));
        std::fs::create_dir_all(old_lock.parent().unwrap()).unwrap();
        std::fs::write(&old_lock, b"").unwrap();
        assert_eq!(
            call(&base, "owner", &alias, "storage.get", "draft", Value::Null).unwrap(),
            7
        );
        assert!(!canonical.exists());
        assert!(legacy.exists());
        call(
            &base,
            "owner",
            &alias,
            "storage.set",
            "draft",
            json!({"slide":4}),
        )
        .unwrap();
        assert!(!legacy.exists());
        assert!(old_lock.exists());
        assert_eq!(
            call(
                &base,
                "owner",
                &workspace,
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap()["slide"],
            4
        );
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join(&filename), b"8").unwrap();
        let before = std::fs::read(canonical.join(&filename)).unwrap();
        assert!(
            call(&base, "owner", &alias, "storage.set", "draft", json!(9))
                .unwrap_err()
                .contains("Conflicting")
        );
        assert_eq!(std::fs::read(legacy.join(&filename)).unwrap(), b"8");
        assert_eq!(std::fs::read(canonical.join(filename)).unwrap(), before);
    }
    #[test]
    fn canonical_reopen_finds_legacy_windows_paths_without_the_verbatim_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        let legacy = legacy_namespace(&base, "owner", &workspace);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join(format!("{}.json", hash("draft"))), b"7").unwrap();
        assert_eq!(
            call(
                &base,
                "owner",
                &workspace.canonicalize().unwrap(),
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap(),
            7
        );
    }
    #[test]
    fn ambiguous_old_relative_namespaces_are_not_assigned_to_a_new_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = Path::new("relative-workspace");
        let root = legacy_namespace(temp.path(), "owner", workspace);
        std::fs::create_dir(&root).unwrap();
        let path = root.join(format!("{}.json", hash("draft")));
        std::fs::write(&path, b"7").unwrap();
        assert!(
            call(
                temp.path(),
                "owner",
                workspace,
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap_err()
            .contains("ambiguous")
        );
        assert_eq!(std::fs::read(path).unwrap(), b"7");
    }
    #[test]
    fn global_byte_quota_blocks_growth_but_allows_recovery_by_shrinking() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        // Sparse fixtures test logical-byte accounting without allocating 64 MiB.
        for index in 0..16 {
            seed(
                &base,
                &format!("seed-{index}"),
                temp.path(),
                4,
                MAX_VALUE_BYTES,
            );
        }
        assert!(
            call(&base, "new", temp.path(), "storage.set", "draft", json!(0))
                .unwrap_err()
                .contains("Global")
        );
        assert!(!namespace(&base, "new", temp.path()).unwrap().exists());
        call(
            &base,
            "seed-0",
            temp.path(),
            "storage.set",
            "seed-0",
            json!(0),
        )
        .unwrap();
        call(&base, "new", temp.path(), "storage.set", "draft", json!(0)).unwrap();
        let _lock = lock(&base).unwrap();
        assert!(
            inventory(&base)
                .unwrap()
                .values()
                .map(|used| used.bytes)
                .sum::<u64>()
                <= MAX_GLOBAL_BYTES
        );
    }
    #[test]
    fn full_namespace_quota_recovers_after_explicit_removal() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        for index in 0..MAX_NAMESPACES {
            seed(&base, &format!("seed-{index}"), temp.path(), 1, 1);
        }
        assert!(
            call(&base, "new", temp.path(), "storage.set", "draft", json!(0))
                .unwrap_err()
                .contains("Global")
        );
        call(
            &base,
            "seed-0",
            temp.path(),
            "storage.remove",
            "seed-0",
            Value::Null,
        )
        .unwrap();
        call(&base, "new", temp.path(), "storage.set", "draft", json!(0)).unwrap();
        let _lock = lock(&base).unwrap();
        assert_eq!(inventory(&base).unwrap().len(), MAX_NAMESPACES);
    }
    #[test]
    fn internal_cleanup_serializes_with_writers_and_preserves_other_keys() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        for plugin in ["one", "two"] {
            call(
                &base,
                plugin,
                temp.path(),
                "storage.set",
                "__host_chat_example",
                json!("internal"),
            )
            .unwrap();
            call(
                &base,
                plugin,
                temp.path(),
                "storage.set",
                "draft",
                json!("keep"),
            )
            .unwrap();
        }
        assert!(remove_internal_key(&base, "draft").is_err());
        remove_internal_key(&base, "__host_chat_example").unwrap();
        for plugin in ["one", "two"] {
            assert!(
                call(
                    &base,
                    plugin,
                    temp.path(),
                    "storage.get",
                    "__host_chat_example",
                    Value::Null
                )
                .unwrap()
                .is_null()
            );
            assert_eq!(
                call(
                    &base,
                    plugin,
                    temp.path(),
                    "storage.get",
                    "draft",
                    Value::Null
                )
                .unwrap(),
                "keep"
            );
        }
    }
    #[test]
    fn damaged_and_oversized_values_do_not_prevent_explicit_repair() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let root = namespace(&base, "owner", temp.path()).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let value = root.join(format!("{}.json", hash("draft")));
        std::fs::write(&value, b"broken JSON").unwrap();
        assert!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap_err()
            .contains("damaged")
        );
        std::fs::File::create(&value)
            .unwrap()
            .set_len(MAX_VALUE_BYTES + 1)
            .unwrap();
        assert!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap_err()
            .contains("1 MiB")
        );
        call(
            &base,
            "owner",
            temp.path(),
            "storage.set",
            "draft",
            json!("repaired"),
        )
        .unwrap();
        assert_eq!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.get",
                "draft",
                Value::Null
            )
            .unwrap(),
            "repaired"
        );
        std::fs::write(base.join(".private-ignored.tmp"), b"not a namespace").unwrap();
        std::fs::write(root.join(".private-orphan.tmp"), b"interrupted").unwrap();
        call(
            &base,
            "owner",
            temp.path(),
            "storage.set",
            "draft",
            json!("updated"),
        )
        .unwrap();
        assert!(!root.join(".private-orphan.tmp").exists());
    }
    #[test]
    fn known_keys_remain_readable_and_removable_when_legacy_scans_exceed_budget() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let root = namespace(&base, "owner", temp.path()).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..1025 {
            std::fs::write(
                root.join(format!("{}.json", hash(&format!("seed-{index}")))),
                b"0",
            )
            .unwrap();
        }
        assert_eq!(
            call(
                &base,
                "owner",
                temp.path(),
                "storage.get",
                "seed-0",
                Value::Null
            )
            .unwrap(),
            0
        );
        call(
            &base,
            "owner",
            temp.path(),
            "storage.remove",
            "seed-0",
            Value::Null,
        )
        .unwrap();
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1024);
    }
    #[test]
    fn process_writer_fixture() {
        let Some(root) = std::env::var_os("POEM_GLOBAL_STORAGE_FIXTURE") else {
            return;
        };
        let root = PathBuf::from(root);
        let worker = std::env::var("POEM_GLOBAL_STORAGE_WORKER").unwrap();
        let result = call(
            &root.join("storage"),
            &format!("contender-{worker}"),
            &root.join("work"),
            "storage.set",
            "draft",
            json!(worker),
        );
        if let Err(error) = &result {
            assert!(error.contains("quota"), "{error}");
        }
        std::fs::write(
            root.join(format!("result-{worker}")),
            if result.is_ok() { "1" } else { "0" },
        )
        .unwrap();
    }
    fn compete(root: &Path) {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "storage::tests::process_writer_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_GLOBAL_STORAGE_FIXTURE", root)
                    .env("POEM_GLOBAL_STORAGE_WORKER", worker.to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for worker in workers {
            let output = worker.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let winners: usize = (0..4)
            .map(|worker| {
                std::fs::read_to_string(root.join(format!("result-{worker}")))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .sum();
        assert_eq!(winners, 1);
    }
    #[test]
    fn independent_processes_cannot_race_past_the_last_namespace() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        for index in 0..MAX_NAMESPACES - 1 {
            seed(&base, &format!("seed-{index}"), &workspace, 1, 1);
        }
        compete(temp.path());
        let _lock = lock(&base).unwrap();
        assert_eq!(inventory(&base).unwrap().len(), MAX_NAMESPACES);
    }
    #[test]
    fn independent_processes_cannot_race_past_the_last_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("storage");
        let workspace = temp.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        for index in 0..16 {
            seed(
                &base,
                &format!("seed-{index}"),
                &workspace,
                4,
                MAX_VALUE_BYTES,
            );
        }
        let tail = namespace(&base, "seed-0", &workspace)
            .unwrap()
            .join(format!("{}.json", hash("seed-0")));
        std::fs::OpenOptions::new()
            .write(true)
            .open(tail)
            .unwrap()
            .set_len(MAX_VALUE_BYTES - 3)
            .unwrap();
        compete(temp.path());
        let _lock = lock(&base).unwrap();
        assert_eq!(
            inventory(&base)
                .unwrap()
                .values()
                .map(|u| u.bytes)
                .sum::<u64>(),
            MAX_GLOBAL_BYTES
        );
    }
}
