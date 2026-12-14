//! Durable at-most-once admission within a bounded window; no business payloads.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub const WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_BYTES: u64 = 64 * 1024;
pub const MAX_GLOBAL_SHARDS: usize = 1024;
pub const MAX_ACTIVE_PRINCIPALS: usize = 128;
pub const MAX_GLOBAL_RESERVED_BYTES: u64 = MAX_BYTES * MAX_GLOBAL_SHARDS as u64;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Claimed,
    Succeeded,
    Failed,
    OutcomeUnknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub issued_ms: u64,
    pub revision: String,
    pub method: String,
    pub input_hash: String,
    pub status: Status,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shard {
    version: u32,
    clock_ms: u64,
    records: BTreeMap<String, Record>,
}
impl Default for Shard {
    fn default() -> Self {
        Self {
            version: 1,
            clock_ms: 0,
            records: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Claim {
    path: PathBuf,
    key: String,
    revision: String,
}
pub fn request_hash(value: &serde_json::Value) -> Result<String, String> {
    struct Canonical<'a>(&'a serde_json::Value);
    impl Serialize for Canonical<'_> {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> std::result::Result<S::Ok, S::Error> {
            use serde::ser::{SerializeMap, SerializeSeq};
            match self.0 {
                serde_json::Value::Object(map) => {
                    let sorted: BTreeMap<_, _> = map.iter().collect();
                    let mut output = serializer.serialize_map(Some(sorted.len()))?;
                    for (key, value) in sorted {
                        output.serialize_entry(key, &Canonical(value))?;
                    }
                    output.end()
                }
                serde_json::Value::Array(values) => {
                    let mut output = serializer.serialize_seq(Some(values.len()))?;
                    for value in values {
                        output.serialize_element(&Canonical(value))?;
                    }
                    output.end()
                }
                value => value.serialize(serializer),
            }
        }
    }
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, &Canonical(value))
        .map_err(|_| "Task input hash encoding failed")?;
    Ok(format!("{:x}", writer.0.finalize()))
}
pub fn now_ms() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())
        .and_then(|time| u64::try_from(time.as_millis()).map_err(|e| e.to_string()))
}
fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn issued(id: &str) -> Result<u64, String> {
    crate::host_contract::validate_task_request_id(id)?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_: .".contains(&b))
        || id.contains(' ')
    {
        return Err("Invalid durable task requestId".into());
    }
    let (timestamp, nonce) = id
        .split_once(':')
        .ok_or("Task requestId must start with Unix milliseconds and ':'")?;
    if timestamp.len() != 13 || nonce.len() < 8 {
        return Err("Task requestId needs a millisecond timestamp and unique nonce".into());
    }
    timestamp
        .parse()
        .map_err(|_| "Invalid task requestId timestamp".into())
}
fn paths(root: &Path, principal: &str, id: &str) -> Result<(PathBuf, String), String> {
    issued(id)?;
    let namespace = root.join(digest(principal));
    for path in [root, namespace.as_path()] {
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("Task ledger cannot use symlinks".into());
        }
    }
    let key = digest(id);
    Ok((namespace.join(format!("{}.json", &key[..2])), key))
}
// All readers, writers and quota reclamation share one OS lock. In particular,
// status requests must never allocate a principal directory or a shard lock.
fn ledger_lock(root: &Path) -> Result<std::fs::File, String> {
    if std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Task ledger cannot use symlinks".into());
    }
    crate::persistence::exclusive_lock(&root.join("ledger.lock"))
}
fn inventory(root: &Path) -> Result<Vec<(PathBuf, Vec<PathBuf>)>, String> {
    let mut inventory = Vec::new();
    for (index, entry) in std::fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= 4096 {
            return Err("Task ledger directory entry budget exceeded".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".tmp") && entry.file_type().map_err(|e| e.to_string())?.is_file() {
            std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
            continue;
        }
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            return Err("Invalid task principal directory".into());
        }
        let mut shards = Vec::new();
        for (index, file) in std::fs::read_dir(entry.path())
            .map_err(|e| e.to_string())?
            .enumerate()
        {
            if index >= 1024 {
                return Err("Task principal directory entry budget exceeded".into());
            }
            let file = file.map_err(|e| e.to_string())?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            if !file.file_type().map_err(|e| e.to_string())?.is_file() {
                return Err("Invalid task ledger entry".into());
            }
            if name.len() == 7
                && name.ends_with(".json")
                && name.as_bytes()[..2].iter().all(|b| b.is_ascii_hexdigit())
            {
                if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
                    return Err("Task ledger shard exceeds budget".into());
                }
                shards.push(file.path());
            } else if name.starts_with(".tmp") {
                // A writer killed before persist may leave its temporary file.
                // The global lock proves no current writer owns it.
                std::fs::remove_file(file.path()).map_err(|e| e.to_string())?;
            } else if !name.ends_with(".lock") {
                return Err("Unexpected task ledger entry".into());
            }
        }
        inventory.push((entry.path(), shards));
    }
    Ok(inventory)
}
fn reserve(root: &Path, path: &Path, clock: &mut u64) -> Result<(), String> {
    let mut inventory = inventory(root)?;
    let needs_room = |items: &Vec<(PathBuf, Vec<PathBuf>)>| {
        let shards: usize = items.iter().map(|(_, files)| files.len()).sum();
        let principals = items.iter().filter(|(_, files)| !files.is_empty()).count();
        let new_shard = !items
            .iter()
            .any(|(_, files)| files.iter().any(|file| file == path));
        let new_principal = !items
            .iter()
            .any(|(dir, files)| Some(dir.as_path()) == path.parent() && !files.is_empty());
        shards + usize::from(new_shard) > MAX_GLOBAL_SHARDS
            || principals + usize::from(new_principal) > MAX_ACTIVE_PRINCIPALS
    };
    if needs_room(&inventory) {
        // Read every candidate before deleting anything; malformed metadata
        // blocks reclamation rather than making an admitted request replayable.
        let mut candidates = Vec::new();
        for (_, files) in &inventory {
            for file in files {
                let shard = read(file)?;
                *clock = (*clock).max(shard.clock_ms);
                candidates.push((file.clone(), shard));
            }
        }
        // A root watermark survives deletion of all shards, including after a
        // clock rollback or a process exit in the middle of reclamation.
        write(
            &root.join("clock.json"),
            &Shard {
                clock_ms: *clock,
                ..Default::default()
            },
        )?;
        for (file, shard) in candidates {
            if shard
                .records
                .values()
                .all(|record| clock.saturating_sub(record.issued_ms) >= WINDOW_MS)
            {
                std::fs::remove_file(file).map_err(|e| e.to_string())?;
                #[cfg(test)]
                if std::env::var_os("POEM_TASK_LEDGER_FIXTURE_RECLAIM_CRASH").is_some() {
                    std::process::exit(87);
                }
            }
        }
        inventory = inventory
            .into_iter()
            .map(|(dir, files)| {
                (
                    dir,
                    files.into_iter().filter(|file| file.exists()).collect(),
                )
            })
            .collect();
        if needs_room(&inventory) {
            return Err(
                "Global plugin task quota reached; wait for the request window to expire".into(),
            );
        }
    }
    // Empty modern namespaces have no persistent per-shard locks. Legacy lock
    // files are deliberately retained; removing a lock inode is unsafe.
    for (dir, files) in &inventory {
        if files.is_empty() {
            let _ = std::fs::remove_dir(dir);
        }
    }
    Ok(())
}
fn read(path: &Path) -> Result<Shard, String> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Task ledger cannot use symlinks".into());
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Shard::default()),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Task ledger shard exceeds budget".into());
    }
    let shard: Shard = serde_json::from_slice(&bytes)
        .map_err(|_| "Task ledger is damaged; admission blocked".to_string())?;
    if shard.version != 1 || shard.records.len() > 128 {
        return Err("Unsupported or oversized task ledger".into());
    }
    Ok(shard)
}
fn write(path: &Path, shard: &Shard) -> Result<(), String> {
    let bytes = serde_json::to_vec(shard).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Task ledger shard exceeds budget".into());
    }
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn claim(
    root: &Path,
    principal: &str,
    revision: &str,
    id: &str,
    method: &str,
    input_hash: &str,
) -> Result<Claim, String> {
    claim_at(root, principal, revision, id, method, input_hash, now_ms()?)
}
fn claim_at(
    root: &Path,
    principal: &str,
    revision: &str,
    id: &str,
    method: &str,
    input_hash: &str,
    now: u64,
) -> Result<Claim, String> {
    let timestamp = issued(id)?;
    if method.len() > 100 || revision.len() > 256 || input_hash.len() != 64 {
        return Err("Invalid task admission metadata".into());
    }
    if timestamp > now.saturating_add(120_000) || now.saturating_sub(timestamp) >= WINDOW_MS {
        return Err(
            "Task requestId expired or clock is inconsistent; inspect actual state before retrying"
                .into(),
        );
    }
    let _lock = ledger_lock(root)?;
    let (path, key) = paths(root, principal, id)?;
    let mut shard = read(&path)?;
    let mut clock = now
        .max(shard.clock_ms)
        .max(read(&root.join("clock.json"))?.clock_ms);
    if timestamp > now.saturating_add(120_000) || clock.saturating_sub(timestamp) >= WINDOW_MS {
        return Err(
            "Task requestId expired or clock is inconsistent; inspect actual state before retrying"
                .into(),
        );
    }
    if let Some(previous) = shard.records.get(&key) {
        return Err(format!(
            "Task already durably registered ({:?}); result may be unavailable; inspect actual state before retrying",
            previous.status
        ));
    }
    shard
        .records
        .retain(|_, record| clock.saturating_sub(record.issued_ms) < WINDOW_MS);
    if shard.records.len() >= 128 {
        return Err(
            "Plugin task admission shard quota reached; wait for the request window to expire"
                .into(),
        );
    }
    reserve(root, &path, &mut clock)?;
    if clock.saturating_sub(timestamp) >= WINDOW_MS {
        return Err(
            "Task requestId expired or clock is inconsistent; inspect actual state before retrying"
                .into(),
        );
    }
    write(
        &root.join("clock.json"),
        &Shard {
            clock_ms: clock,
            ..Default::default()
        },
    )?;
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    shard.clock_ms = clock;
    shard.records.insert(
        key.clone(),
        Record {
            issued_ms: timestamp,
            revision: digest(revision),
            method: method.into(),
            input_hash: input_hash.into(),
            status: Status::Claimed,
        },
    );
    write(&path, &shard)?;
    Ok(Claim {
        path,
        key,
        revision: digest(revision),
    })
}
pub fn complete(claim: &Claim, status: Status) -> Result<(), String> {
    let root = claim
        .path
        .parent()
        .and_then(Path::parent)
        .ok_or("Invalid task ledger path")?;
    let _lock = ledger_lock(root)?;
    let mut shard = read(&claim.path)?;
    let record = shard
        .records
        .get_mut(&claim.key)
        .ok_or("Task admission record missing")?;
    if record.revision != claim.revision {
        return Err("Task admission revision changed".into());
    }
    if record.status != Status::Claimed {
        return if record.status == status {
            Ok(())
        } else {
            Err("Task completion is already recorded".into())
        };
    }
    record.status = status;
    write(&claim.path, &shard)
}
pub fn lookup(root: &Path, principal: &str, id: &str) -> Result<Option<Record>, String> {
    let (path, key) = paths(root, principal, id)?;
    if !root.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let _lock = ledger_lock(root)?;
    Ok(read(&path)?.records.remove(&key))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn process_claim_fixture() {
        let Some(root) = std::env::var_os("POEM_TASK_LEDGER_FIXTURE_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let id = std::env::var("POEM_TASK_LEDGER_FIXTURE_ID").unwrap();
        let principal = std::env::var("POEM_TASK_LEDGER_FIXTURE_PRINCIPAL")
            .unwrap_or_else(|_| "principal".into());
        if let Ok(claim) = claim(
            &root,
            &principal,
            "revision",
            &id,
            "tools.call",
            &"a".repeat(64),
        ) {
            if std::env::var("POEM_TASK_LEDGER_FIXTURE_CRASH").is_ok() {
                std::process::exit(86);
            }
            let mut effect = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(root.join("effects"))
                .unwrap();
            effect.write_all(b"x").unwrap();
            complete(&claim, Status::Succeeded).unwrap();
        }
    }
    fn child(root: &Path, id: &str, crash: bool) -> std::process::Child {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "task_ledger::tests::process_claim_fixture",
                "--nocapture",
            ])
            .env("POEM_TASK_LEDGER_FIXTURE_ROOT", root)
            .env("POEM_TASK_LEDGER_FIXTURE_ID", id)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        if crash {
            command.env("POEM_TASK_LEDGER_FIXTURE_CRASH", "1");
        }
        command.spawn().unwrap()
    }
    #[test]
    fn independent_processes_execute_once_and_crash_claims_remain_unknown() {
        let root = tempfile::tempdir().unwrap();
        let id = format!("{}:multi-process-nonce", now_ms().unwrap());
        let children: Vec<_> = (0..6).map(|_| child(root.path(), &id, false)).collect();
        for child in children {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(std::fs::read(root.path().join("effects")).unwrap(), b"x");
        let id = format!("{}:crashing-process-nonce", now_ms().unwrap());
        assert_eq!(
            child(root.path(), &id, true)
                .wait_with_output()
                .unwrap()
                .status
                .code(),
            Some(86)
        );
        assert_eq!(
            lookup(root.path(), "principal", &id)
                .unwrap()
                .unwrap()
                .status,
            Status::Claimed
        );
        assert!(
            claim(
                root.path(),
                "principal",
                "revision",
                &id,
                "tools.call",
                &"a".repeat(64)
            )
            .is_err()
        );
    }
    #[test]
    fn restarts_revisions_expiry_and_clock_rollback_cannot_replay() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_790_000_000_000;
        let id = format!("{now}:unique-nonce");
        let hash = "a".repeat(64);
        let claim = claim_at(
            root.path(),
            "principal",
            "revision",
            &id,
            "tools.call",
            &hash,
            now,
        )
        .unwrap();
        assert!(
            claim_at(
                root.path(),
                "principal",
                "revision",
                &id,
                "tools.call",
                &hash,
                now
            )
            .is_err()
        );
        complete(&claim, Status::Succeeded).unwrap();
        assert_eq!(
            lookup(root.path(), "principal", &id)
                .unwrap()
                .unwrap()
                .status,
            Status::Succeeded
        );
        assert!(
            claim_at(
                root.path(),
                "principal",
                "upgraded-revision",
                &id,
                "tools.call",
                &hash,
                now
            )
            .is_err()
        );
        assert!(
            claim_at(
                root.path(),
                "principal",
                "revision",
                &id,
                "tools.call",
                &hash,
                now + WINDOW_MS
            )
            .is_err()
        );
        let (path, _) = paths(root.path(), "principal", &id).unwrap();
        let mut shard = read(&path).unwrap();
        shard.clock_ms = now + WINDOW_MS;
        shard.records.clear();
        write(&path, &shard).unwrap();
        assert!(
            claim_at(
                root.path(),
                "principal",
                "revision",
                &id,
                "tools.call",
                &hash,
                now
            )
            .is_err()
        );
        assert!(
            claim_at(
                root.path(),
                "other-principal",
                "revision",
                &id,
                "tools.call",
                &hash,
                now
            )
            .is_ok()
        );
    }
    #[test]
    fn canonical_request_hash_matches_existing_utf8_and_escaped_wire_bytes() {
        let value: serde_json::Value =
            serde_json::from_str(r#"{"b":null,"a":[3,{"z":false,"x":"中文\n"}]}"#).unwrap();
        let canonical = r#"{"a":[3,{"x":"中文\n","z":false}],"b":null}"#;
        assert_eq!(request_hash(&value).unwrap(), digest(canonical));
        assert_ne!(
            request_hash(&serde_json::json!([1, 2])).unwrap(),
            request_hash(&serde_json::json!([2, 1])).unwrap()
        );
    }
    #[test]
    fn raw_payloads_are_not_persisted_and_corruption_blocks_admission() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_790_000_000_000;
        let id = format!("{now}:private-nonce");
        assert_eq!(
            request_hash(&serde_json::json!({"a":1,"b":{"y":2,"x":1}})).unwrap(),
            request_hash(
                &serde_json::from_str::<serde_json::Value>(r#"{"b":{"x":1,"y":2},"a":1}"#).unwrap()
            )
            .unwrap()
        );
        let claim = claim_at(
            root.path(),
            "principal",
            "revision",
            &id,
            "chat.send",
            &digest("private prompt and secret input"),
            now,
        )
        .unwrap();
        let bytes = std::fs::read_to_string(&claim.path).unwrap();
        assert!(!bytes.contains("private prompt"));
        assert!(!bytes.contains("private-nonce"));
        std::fs::write(&claim.path, "broken").unwrap();
        assert!(complete(&claim, Status::Succeeded).is_err());
        assert!(
            claim_at(
                root.path(),
                "principal",
                "revision",
                &id,
                "chat.send",
                &digest("input"),
                now
            )
            .is_err()
        );
    }
    fn seed(root: &Path, principal: &str, count: usize, now: u64) {
        let namespace = root.join(digest(principal));
        std::fs::create_dir_all(&namespace).unwrap();
        for index in 0..count {
            let shard = Shard {
                clock_ms: now,
                records: BTreeMap::from([(
                    digest("seed"),
                    Record {
                        issued_ms: now,
                        revision: digest("revision"),
                        method: "tools.call".into(),
                        input_hash: digest("input"),
                        status: Status::Claimed,
                    },
                )]),
                ..Default::default()
            };
            std::fs::write(
                namespace.join(format!("{index:02x}.json")),
                serde_json::to_vec(&shard).unwrap(),
            )
            .unwrap();
        }
    }
    #[test]
    fn principal_quota_reclaims_expired_records_without_reopening_the_replay_window() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_790_000_000_000;
        for index in 0..MAX_ACTIVE_PRINCIPALS {
            seed(root.path(), &format!("principal-{index}"), 1, now);
        }
        let id = format!("{now}:new-principal-nonce");
        assert!(
            claim_at(
                root.path(),
                "new",
                "revision",
                &id,
                "tools.call",
                &digest("input"),
                now
            )
            .unwrap_err()
            .contains("Global")
        );
        assert!(!root.path().join(digest("new")).exists());
        let later = now + WINDOW_MS;
        claim_at(
            root.path(),
            "new",
            "revision",
            &format!("{later}:new-principal-nonce"),
            "tools.call",
            &digest("input"),
            later,
        )
        .unwrap();
        let inventory = inventory(root.path()).unwrap();
        assert_eq!(inventory.len(), 1);
        assert!(
            claim_at(
                root.path(),
                "old-clock",
                "revision",
                &id,
                "tools.call",
                &digest("input"),
                now
            )
            .unwrap_err()
            .contains("expired")
        );
        assert!(!root.path().join(digest("old-clock")).exists());
    }
    #[test]
    fn shard_quota_blocks_new_files_but_existing_shards_can_accept_work() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_790_000_000_000;
        for index in 0..MAX_GLOBAL_SHARDS / 256 {
            seed(root.path(), &format!("principal-{index}"), 256, now);
        }
        assert!(
            claim_at(
                root.path(),
                "overflow",
                "revision",
                &format!("{now}:overflow-nonce"),
                "tools.call",
                &digest("input"),
                now
            )
            .unwrap_err()
            .contains("Global")
        );
        claim_at(
            root.path(),
            "principal-0",
            "revision",
            &format!("{now}:existing-shard-nonce"),
            "tools.call",
            &digest("input"),
            now,
        )
        .unwrap();
        assert_eq!(
            inventory(root.path())
                .unwrap()
                .iter()
                .map(|(_, files)| files.len())
                .sum::<usize>(),
            MAX_GLOBAL_SHARDS
        );
        assert_eq!(MAX_GLOBAL_RESERVED_BYTES, 64 * 1024 * 1024);
    }
    #[test]
    fn unknown_status_requests_and_invalid_claims_do_not_allocate_namespaces() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("absent");
        let now = now_ms().unwrap();
        for index in 0..300 {
            assert!(
                lookup(
                    &root,
                    &format!("unknown-{index}"),
                    &format!("{now}:unknown-nonce-{index}")
                )
                .unwrap()
                .is_none()
            );
        }
        assert!(!root.exists());
        assert!(
            claim(
                &root,
                "bad",
                "revision",
                "bad-id",
                "tools.call",
                &digest("input")
            )
            .is_err()
        );
        assert!(!root.exists());
        claim(
            &root,
            "real",
            "revision",
            &format!("{now}:real-request-nonce"),
            "tools.call",
            &digest("input"),
        )
        .unwrap();
        for index in 0..300 {
            assert!(
                lookup(
                    &root,
                    &format!("unknown-{index}"),
                    &format!("{now}:unknown-nonce-{index}")
                )
                .unwrap()
                .is_none()
            );
        }
        assert_eq!(inventory(&root).unwrap().len(), 1);
    }
    #[test]
    fn independent_principals_cannot_race_past_the_global_quota() {
        let root = tempfile::tempdir().unwrap();
        let now = now_ms().unwrap();
        for index in 0..MAX_ACTIVE_PRINCIPALS - 1 {
            seed(root.path(), &format!("seed-{index}"), 1, now);
        }
        let children: Vec<_> = (0..6)
            .map(|index| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "task_ledger::tests::process_claim_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_TASK_LEDGER_FIXTURE_ROOT", root.path())
                    .env(
                        "POEM_TASK_LEDGER_FIXTURE_ID",
                        format!("{now}:quota-race-nonce"),
                    )
                    .env(
                        "POEM_TASK_LEDGER_FIXTURE_PRINCIPAL",
                        format!("racing-{index}"),
                    )
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for child in children {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(std::fs::read(root.path().join("effects")).unwrap(), b"x");
        assert_eq!(
            inventory(root.path())
                .unwrap()
                .iter()
                .filter(|(_, files)| !files.is_empty())
                .count(),
            MAX_ACTIVE_PRINCIPALS
        );
    }
    #[test]
    fn process_exit_during_reclamation_keeps_the_root_replay_watermark() {
        let root = tempfile::tempdir().unwrap();
        let now = now_ms().unwrap();
        let old = now - WINDOW_MS;
        for index in 0..MAX_ACTIVE_PRINCIPALS {
            seed(root.path(), &format!("expired-{index}"), 1, old);
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "task_ledger::tests::process_claim_fixture",
                "--nocapture",
            ])
            .env("POEM_TASK_LEDGER_FIXTURE_ROOT", root.path())
            .env(
                "POEM_TASK_LEDGER_FIXTURE_ID",
                format!("{now}:reclaim-crash-nonce"),
            )
            .env("POEM_TASK_LEDGER_FIXTURE_RECLAIM_CRASH", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(87));
        assert!(read(&root.path().join("clock.json")).unwrap().clock_ms >= now);
        assert!(
            claim_at(
                root.path(),
                "rollback",
                "revision",
                &format!("{old}:rollback-nonce"),
                "tools.call",
                &digest("input"),
                old
            )
            .unwrap_err()
            .contains("expired")
        );
        claim(
            root.path(),
            "restart",
            "revision",
            &format!("{}:restart-nonce", now_ms().unwrap()),
            "tools.call",
            &digest("input"),
        )
        .unwrap();
    }
}
