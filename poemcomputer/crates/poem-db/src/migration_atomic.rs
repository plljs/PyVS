//! Import into a private database, then publish without replacing an existing DB.
use super::{MigrationResult, MigrationRunner};
use crate::{
    DatabaseError, DatabaseResult, MemoryStore, ThreadStore,
    sqlite_async::{SqliteMemoryStore, SqliteThreadStore},
    types::*,
};
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

fn invalid(reason: impl Into<String>) -> DatabaseError {
    DatabaseError::Migration(reason.into())
}
type Files = BTreeMap<String, Vec<u8>>;

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: u32,
    source: PathBuf,
    database: PathBuf,
    fingerprint: String,
    result: MigrationResult,
}

#[derive(Serialize, Deserialize)]
struct BackupReceipt {
    version: u32,
    source: PathBuf,
    database: PathBuf,
    fingerprint: String,
}
fn backup_receipt_path(backup: &Path) -> PathBuf {
    backup.with_extension("migration-receipt.json")
}

fn snapshot(root: &Path) -> DatabaseResult<Files> {
    fn visit(root: &Path, path: &Path, files: &mut Files, size: &mut usize) -> DatabaseResult<()> {
        if path.components().count() > root.components().count() + 128 || files.len() > 100_000 {
            return Err(invalid("Migration tree exceeds its depth or entry budget"));
        }
        let metadata = fs::symlink_metadata(path)?;
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let link = metadata.file_type().is_symlink();
        if link {
            return Err(invalid(format!(
                "Migration source contains a link or reparse point: {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                visit(root, &entry?.path(), files, size)?;
            }
        } else if metadata.is_file() {
            let mut bytes = Vec::new();
            File::open(path)?
                .take(64 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            *size = size
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("Migration size overflow"))?;
            if bytes.len() > 64 * 1024 * 1024 || *size > 512 * 1024 * 1024 {
                return Err(invalid(
                    "Migration exceeds 64 MiB per file or 512 MiB total; split the source first",
                ));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|e| invalid(e.to_string()))?;
            let relative = relative
                .to_str()
                .ok_or_else(|| invalid("Migration paths must be valid Unicode"))?
                .to_owned();
            #[cfg(windows)]
            let relative = relative.replace('\\', "/");
            if files.insert(relative, bytes).is_some() {
                return Err(invalid("Migration paths collide"));
            }
        } else {
            return Err(invalid(format!(
                "Unsupported migration entry: {}",
                path.display()
            )));
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files, &mut 0)?;
    Ok(files)
}

fn fingerprint(files: &Files) -> String {
    let mut hash = Sha256::new();
    for (name, bytes) in files {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    format!("{:x}", hash.finalize())
}

fn copy_files(files: &Files, target: &Path) -> DatabaseResult<()> {
    for (name, bytes) in files {
        let path = target.join(name);
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| invalid("Missing backup parent"))?,
        )?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    Ok(())
}

fn paths(runner: &MigrationRunner) -> DatabaseResult<(PathBuf, PathBuf, File)> {
    let source = runner.jsonl_root.canonicalize()?;
    let parent = runner
        .db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let database = parent.canonicalize()?.join(
        runner
            .db_path
            .file_name()
            .ok_or_else(|| invalid("Database requires a file name"))?,
    );
    if database.starts_with(&source) {
        return Err(invalid(
            "Destination database must be outside the source tree",
        ));
    }
    let mut name = database.as_os_str().to_owned();
    name.push(".migration.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(PathBuf::from(name))?;
    lock.try_lock()
        .map_err(|_| invalid("Another migration or rollback is running"))?;
    Ok((source, database, lock))
}

pub(super) async fn run(runner: &MigrationRunner) -> DatabaseResult<MigrationResult> {
    if !runner.jsonl_root.exists() {
        if runner.db_path.exists() {
            return Err(invalid(
                "Source tree is missing; an existing database cannot be verified as a completed migration",
            ));
        }
        return Ok(empty_result());
    }
    let (source, database, _lock) = paths(runner)?;
    let files = snapshot(&source)?;
    let digest = fingerprint(&files);
    if database.exists() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&database)
                    .read_only(true)
                    .create_if_missing(false),
            )
            .await?;
        let saved = sqlx::query_scalar::<_, String>(
            "SELECT receipt FROM poem_jsonl_migration WHERE singleton=1",
        )
        .fetch_optional(&pool)
        .await;
        pool.close().await;
        let receipt: Receipt = serde_json::from_str(&saved.map_err(|_| invalid("Existing database has no completed migration receipt; refusing to treat a partial or unrelated DB as success"))?.ok_or_else(|| invalid("Migration receipt is missing"))?)?;
        if receipt.version != 1
            || receipt.source != source
            || receipt.database != database
            || receipt.fingerprint != digest
        {
            return Err(invalid(
                "Existing migration receipt differs from the source; preserve both copies and resolve the conflict",
            ));
        }
        if runner.delete_jsonl {
            mark_migrated(&source, &digest)?;
        }
        let mut result = receipt.result;
        result.backup_created = result
            .backup_path
            .as_ref()
            .is_some_and(|path| path.is_dir());
        return Ok(result);
    }
    let sessions = files
        .keys()
        .filter_map(|name| {
            name.split_once('/')
                .filter(|(_, file)| {
                    matches!(
                        *file,
                        "transcript.jsonl"
                            | "transcript.poemai.txt"
                            | "goals.jsonl"
                            | "memories.jsonl"
                    )
                })
                .map(|(session, _)| session.to_string())
        })
        .collect::<BTreeSet<_>>();
    if sessions.is_empty() {
        return Ok(empty_result());
    }
    let mut result = empty_result();
    if runner.create_backup {
        let backup = tempfile::Builder::new()
            .prefix("jsonl-backup-")
            .tempdir_in(
                source
                    .parent()
                    .ok_or_else(|| invalid("Source has no parent"))?,
            )?;
        copy_files(&files, backup.path())?;
        if fingerprint(&snapshot(backup.path())?) != digest {
            return Err(invalid("Backup verification failed"));
        }
        let receipt = BackupReceipt {
            version: 1,
            source: source.clone(),
            database: database.clone(),
            fingerprint: digest.clone(),
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(backup_receipt_path(backup.path()))?;
        file.write_all(&serde_json::to_vec(&receipt)?)?;
        file.sync_all()?;
        result.backup_path = Some(backup.keep());
        result.backup_created = true;
    }
    let staging = tempfile::Builder::new()
        .prefix(".poem-jsonl-")
        .suffix(".sqlite")
        .tempfile_in(
            database
                .parent()
                .ok_or_else(|| invalid("Database has no parent"))?,
        )?
        .into_temp_path();
    let store = SqliteThreadStore::new(&staging).await?;
    let imported = import(&store, &files, &sessions, &mut result).await;
    let completed = async {
        imported?;
        if fingerprint(&snapshot(&source)?) != digest { return Err(invalid("Source changed during migration; nothing was published")); }
        let receipt = Receipt { version: 1, source: source.clone(), database: database.clone(), fingerprint: digest.clone(), result: result.clone() };
        sqlx::query("CREATE TABLE poem_jsonl_migration(singleton INTEGER PRIMARY KEY CHECK(singleton=1),receipt TEXT NOT NULL)").execute(store.pool()).await?;
        sqlx::query("INSERT INTO poem_jsonl_migration VALUES(1,?)").bind(serde_json::to_string(&receipt)?).execute(store.pool()).await?;
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(store.pool()).await?;
        if integrity != "ok" { return Err(invalid(format!("SQLite integrity check failed: {integrity}"))); }
        let violations = sqlx::query("PRAGMA foreign_key_check").fetch_all(store.pool()).await?;
        if !violations.is_empty() { return Err(invalid("Imported database contains broken references")); }
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(store.pool()).await?;
        Ok(())
    }.await;
    store.close().await;
    completed?;
    // FlushFileBuffers requires a writable handle on Windows. Drop this
    // handle before no-clobber publication so it cannot block the rename.
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&staging)?
        .sync_all()?;
    publish_database(staging, &database).await?;
    #[cfg(unix)]
    File::open(database.parent().unwrap())?.sync_all()?;
    if runner.delete_jsonl {
        mark_migrated(&source, &digest)?;
    }
    Ok(result)
}

async fn publish_database(staging: tempfile::TempPath, database: &Path) -> DatabaseResult<()> {
    let mut staging = staging;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match staging.persist_noclobber(database) {
            Ok(()) => return Ok(()),
            Err(error) => {
                // SQLite or a file scanner can briefly retain a Windows handle
                // after pool shutdown. Retry only sharing/lock violations and
                // keep no-clobber publication on every attempt.
                let retryable = {
                    #[cfg(windows)]
                    {
                        matches!(error.error.raw_os_error(), Some(32 | 33))
                    }
                    #[cfg(not(windows))]
                    {
                        false
                    }
                };
                if retryable && std::time::Instant::now() < deadline {
                    staging = error.path;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    continue;
                }
                return Err(invalid(format!(
                    "Database was not published; destination may have appeared concurrently: {}",
                    error.error
                )));
            }
        }
    }
}

fn empty_result() -> MigrationResult {
    MigrationResult {
        threads_count: 0,
        events_count: 0,
        goals_count: 0,
        memories_count: 0,
        backup_created: false,
        backup_path: None,
        errors: Vec::new(),
    }
}
fn mark_migrated(source: &Path, digest: &str) -> DatabaseResult<()> {
    let marker = source.with_extension("migrated");
    if marker.exists() {
        if fs::read_to_string(&marker)? != digest {
            return Err(invalid(
                "Database committed, but migration marker conflicts; original sources are intact",
            ));
        }
        return Ok(());
    }
    let mut marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)?;
    marker.write_all(digest.as_bytes())?;
    marker.sync_all()?;
    Ok(())
}

fn document(files: &Files, name: &str) -> DatabaseResult<Option<Value>> {
    files
        .get(name)
        .map(|bytes| serde_json::from_slice(bytes).map_err(DatabaseError::from))
        .transpose()
}
fn lines<'a>(files: &'a Files, name: &str) -> DatabaseResult<Vec<(usize, &'a str)>> {
    let Some(bytes) = files.get(name) else {
        return Ok(Vec::new());
    };
    let text = std::str::from_utf8(bytes).map_err(|e| invalid(format!("{name}: {e}")))?;
    Ok(text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| (index + 1, line))
        .collect())
}
fn owner(value: &Value, session: &SessionId) -> DatabaseResult<()> {
    if value
        .get("thread_id")
        .and_then(Value::as_str)
        .is_some_and(|id| id != session.as_str())
    {
        return Err(invalid(
            "Legacy record thread_id differs from its owning session",
        ));
    }
    Ok(())
}

async fn import(
    store: &SqliteThreadStore,
    files: &Files,
    sessions: &BTreeSet<String>,
    result: &mut MigrationResult,
) -> DatabaseResult<()> {
    let now = chrono::Utc::now().timestamp();
    let mut memory_ids = BTreeSet::new();
    // Preserve every source file, including extensions this version cannot project.
    sqlx::query(
        "CREATE TABLE poem_jsonl_source_files(path TEXT PRIMARY KEY,contents BLOB NOT NULL)",
    )
    .execute(store.pool())
    .await?;
    for (name, bytes) in files {
        sqlx::query("INSERT INTO poem_jsonl_source_files VALUES(?,?)")
            .bind(name)
            .bind(bytes)
            .execute(store.pool())
            .await?;
    }
    let memories = SqliteMemoryStore::from_pool(store.pool().clone());
    for name in sessions {
        let session = SessionId::new(name).map_err(|e| invalid(e.to_string()))?;
        let metadata =
            document(files, &format!("{name}/metadata.json"))?.unwrap_or_else(|| json!({}));
        if !metadata.is_object() {
            return Err(invalid("Session metadata must be an object"));
        }
        let status = metadata
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("active");
        if ThreadStatus::from_str(status).is_none() {
            return Err(invalid("Unknown legacy thread status"));
        }
        sqlx::query("INSERT INTO threads(id,name,created_at,updated_at,working_dir,model,status,message_count,parent_thread_id,metadata_json) VALUES(?,?,?,?,?,?,?,0,?,?)")
            .bind(name).bind(metadata.get("name").and_then(Value::as_str)).bind(metadata.get("created_at").and_then(Value::as_i64).unwrap_or(now))
            .bind(metadata.get("updated_at").and_then(Value::as_i64).unwrap_or(now)).bind(metadata.get("working_dir").or_else(||metadata.get("working_directory")).and_then(Value::as_str).unwrap_or("."))
            .bind(metadata.get("model").and_then(Value::as_str)).bind(status).bind(metadata.get("parent_thread_id").and_then(Value::as_str)).bind(metadata.to_string()).execute(store.pool()).await?;
        result.threads_count += 1;
        let transcript = if files.contains_key(&format!("{name}/transcript.jsonl")) {
            format!("{name}/transcript.jsonl")
        } else {
            format!("{name}/transcript.poemai.txt")
        };
        let mut events = Vec::new();
        for (number, line) in lines(files, &transcript)? {
            let value = if transcript.ends_with(".jsonl") || line.trim_start().starts_with('{') {
                serde_json::from_str::<Value>(line)
                    .map_err(|e| invalid(format!("{transcript}:{number}: {e}")))?
            } else if let Some((kind, encoded)) = line.split_once('\t') {
                if kind.is_empty() {
                    return Err(invalid(format!(
                        "{transcript}:{number}: missing entry kind"
                    )));
                }
                json!({"kind":kind,"encoded_text":encoded,"raw":line})
            } else if line.starts_with("user:") || line.starts_with("assistant:") {
                json!({"kind":"message","text":line})
            } else {
                return Err(invalid(format!(
                    "{transcript}:{number}: unrecognized transcript format"
                )));
            };
            if !value.is_object() {
                return Err(invalid(format!(
                    "{transcript}:{number}: expected an object"
                )));
            }
            owner(&value, &session)?;
            let kind = value
                .get("kind")
                .and_then(Value::as_str)
                .and_then(EventKind::from_str)
                .unwrap_or(EventKind::Custom);
            events.push(SessionEvent {
                id: None,
                thread_id: session.clone(),
                kind,
                timestamp: value
                    .get("timestamp")
                    .and_then(Value::as_i64)
                    .unwrap_or(now),
                content: value.get("content").cloned().unwrap_or(value),
            });
        }
        store.append_events(&session, &events).await?;
        result.events_count += events.len();
        for (number, line) in lines(files, &format!("{name}/goals.jsonl"))? {
            let value: Value = serde_json::from_str(line)?;
            owner(&value, &session)?;
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid(format!("{name}/goals.jsonl:{number}: missing goal ID")))?;
            let status = value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            if GoalStatus::from_str(status).is_none() {
                return Err(invalid("Unknown legacy goal status"));
            }
            let progress = value.get("progress").and_then(Value::as_f64).unwrap_or(0.0);
            if !(0.0..=1.0).contains(&progress) {
                return Err(invalid("Legacy goal progress must be between zero and one"));
            }
            let sub_goals: Vec<String> = serde_json::from_value(
                value.get("sub_goals").cloned().unwrap_or_else(|| json!([])),
            )?;
            sqlx::query("INSERT INTO goals(id,thread_id,description,status,created_at,updated_at,progress,parent_goal_id,sub_goals_json) VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(id).bind(name).bind(value.get("description").or_else(||value.get("title")).and_then(Value::as_str).ok_or_else(||invalid("Missing goal description"))?)
                .bind(status).bind(value.get("created_at").and_then(Value::as_i64).unwrap_or(now)).bind(value.get("updated_at").and_then(Value::as_i64).unwrap_or(now)).bind(progress)
                .bind(value.get("parent_goal_id").and_then(Value::as_str)).bind(serde_json::to_string(&sub_goals)?).execute(store.pool()).await?;
            result.goals_count += 1;
        }
        let mut entries = Vec::new();
        for (number, line) in lines(files, &format!("{name}/memories.jsonl"))? {
            let value: Value = serde_json::from_str(line)?;
            owner(&value, &session)?;
            let key = value
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("Legacy memory requires a key"))?;
            let text = value
                .get("value")
                .or_else(|| value.get("content"))
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("Legacy memory requires a string value"))?;
            let mut defaults = serde_json::to_value(MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                text.into(),
            ))?;
            defaults["id"] = json!(format!(
                "legacy-{:x}",
                Sha256::digest(format!("{name}:{number}:{line}").as_bytes())
            ));
            for (key, value) in value
                .as_object()
                .ok_or_else(|| invalid("Legacy memory must be an object"))?
            {
                defaults[key] = value.clone();
            }
            let memory: MemoryEntry = serde_json::from_value(defaults)?;
            if !memory_ids.insert(memory.id.clone()) {
                return Err(invalid(
                    "Duplicate legacy memory ID; refusing to overwrite another record",
                ));
            }
            entries.push(memory);
        }
        result.memories_count += memories
            .import_memories(
                &MemoryAccessContext::system(),
                MemoryExportBundle {
                    schema_version: 1,
                    source_workspace_id: String::new(),
                    exported_at: now,
                    entries,
                },
                MemoryImportPolicy::PreserveSourceWorkspace,
            )
            .await? as usize;
    }
    Ok(())
}

pub(super) fn rollback(runner: &MigrationRunner, backup: &Path) -> DatabaseResult<()> {
    let (source, database, _lock) = paths(runner)?;
    let backup = backup.canonicalize()?;
    if backup.starts_with(&source) || source.starts_with(&backup) || database.starts_with(&backup) {
        return Err(invalid("Backup and live data must not overlap"));
    }
    let files = snapshot(&backup)?;
    let receipt: BackupReceipt =
        serde_json::from_slice(&fs::read(backup_receipt_path(&backup)).map_err(|e| {
            invalid(format!(
                "Backup has no verified origin receipt; live data was not touched: {e}"
            ))
        })?)?;
    if receipt.version != 1
        || receipt.source != source
        || receipt.database != database
        || receipt.fingerprint != fingerprint(&files)
    {
        return Err(invalid(
            "Backup origin or contents changed; live data was not touched",
        ));
    }
    // Validate and stage the entire restore before touching either live path.
    if !files.keys().any(|name| {
        name.ends_with("/transcript.jsonl")
            || name.ends_with("/transcript.poemai.txt")
            || name.ends_with("/goals.jsonl")
            || name.ends_with("/memories.jsonl")
    }) {
        return Err(invalid("Backup does not contain recognizable session data"));
    }
    for suffix in ["-wal", "-shm"] {
        let mut path = database.as_os_str().to_owned();
        path.push(suffix);
        if Path::new(&path).exists() {
            return Err(invalid(
                "Close and checkpoint SQLite connections before rollback",
            ));
        }
    }
    let staging = tempfile::Builder::new()
        .prefix(".poem-restore-")
        .tempdir_in(
            source
                .parent()
                .ok_or_else(|| invalid("Source has no parent"))?,
        )?;
    copy_files(&files, staging.path())?;
    if snapshot(staging.path())? != files {
        return Err(invalid("Restore staging verification failed"));
    }
    let nonce = uuid::Uuid::now_v7();
    let saved_source = source.with_file_name(format!(
        "{}.before-rollback-{nonce}",
        source.file_name().unwrap().to_string_lossy()
    ));
    let saved_database = database.with_file_name(format!(
        "{}.before-rollback-{nonce}",
        database.file_name().unwrap().to_string_lossy()
    ));
    let had_database = database.exists();
    if had_database {
        fs::rename(&database, &saved_database)?;
    }
    if let Err(error) = fs::rename(&source, &saved_source) {
        if had_database {
            fs::rename(&saved_database, &database)?;
        }
        return Err(error.into());
    }
    if let Err(error) = fs::rename(staging.path(), &source) {
        fs::rename(&saved_source, &source)?;
        if had_database {
            fs::rename(&saved_database, &database)?;
        }
        return Err(error.into());
    }
    // Previous source and database remain recoverable under the recorded names.
    tracing::info!(source_backup=%saved_source.display(), database_backup=%saved_database.display(), "Migration rollback preserved previous live data");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn database_publication_waits_for_a_transient_windows_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        fs::write(staging.path(), b"verified database").unwrap();
        let held = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(staging.path())
            .unwrap();
        let staging = staging.into_temp_path();
        let destination = root.path().join("published.sqlite");
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
            drop(held);
        });
        publish_database(staging, &destination).await.unwrap();
        release.await.unwrap();
        assert_eq!(fs::read(destination).unwrap(), b"verified database");
    }

    #[tokio::test]
    async fn database_publication_never_replaces_an_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        fs::write(staging.path(), b"new database").unwrap();
        let destination = root.path().join("existing.sqlite");
        fs::write(&destination, b"existing database").unwrap();
        assert!(
            publish_database(staging.into_temp_path(), &destination)
                .await
                .is_err()
        );
        assert_eq!(fs::read(destination).unwrap(), b"existing database");
    }
    fn fixture(root: &Path) -> (PathBuf, PathBuf) {
        let source = root.join("sessions");
        let session = source.join("original-session");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("metadata.json"),
            r#"{"name":"original","created_at":10,"updated_at":20,"working_dir":"/original"}"#,
        )
        .unwrap();
        fs::write(session.join("transcript.jsonl"), "{\"kind\":\"message\",\"thread_id\":\"original-session\",\"content\":{\"text\":\"saved\"},\"timestamp\":123}\n{\"type\":\"future-record\",\"payload\":{\"unchanged\":true}}\n").unwrap();
        fs::write(session.join("goals.jsonl"), r#"{"id":"original-goal","description":"complete","status":"completed","progress":1.0,"created_at":11,"updated_at":22}"#).unwrap();
        fs::write(session.join("memories.jsonl"), "{\"id\":\"memory-session\",\"scope\":\"session\",\"key\":\"same-key\",\"value\":\"session-value\",\"created_at\":12,\"updated_at\":23}\n{\"id\":\"memory-project\",\"scope\":\"project\",\"key\":\"same-key\",\"value\":\"project-value\",\"created_at\":13,\"updated_at\":24}\n").unwrap();
        fs::write(session.join("future.bin"), [0, 255, 7]).unwrap();
        (source, root.join("import.sqlite"))
    }

    #[tokio::test]
    async fn atomic_import_preserves_original_ids_timestamps_and_raw_files_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let (source, database) = fixture(temp.path());
        let runner = MigrationRunner::new(&source, &database).with_delete_jsonl(true);
        let first = runner.run().await.unwrap();
        assert_eq!(
            (
                first.threads_count,
                first.events_count,
                first.goals_count,
                first.memories_count
            ),
            (1, 2, 1, 2)
        );
        assert!(first.backup_created);
        assert!(source.join("original-session/transcript.jsonl").is_file());
        let store = SqliteThreadStore::new(&database).await.unwrap();
        let thread = store
            .read_thread(&SessionId::new("original-session").unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(thread.created_at, 10);
        assert_eq!(thread.updated_at, 20);
        let event: (String, i64) =
            sqlx::query_as("SELECT content,timestamp FROM session_events WHERE kind='message'")
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&event.0).unwrap()["text"],
            "saved"
        );
        assert_eq!(event.1, 123);
        let goal: (String, String, i64, f64) =
            sqlx::query_as("SELECT id,status,created_at,progress FROM goals")
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(goal, ("original-goal".into(), "completed".into(), 11, 1.0));
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM memories ORDER BY id")
            .fetch_all(store.pool())
            .await
            .unwrap();
        assert_eq!(ids, ["memory-project", "memory-session"]);
        let raw: Vec<u8> = sqlx::query_scalar(
            "SELECT contents FROM poem_jsonl_source_files WHERE path='original-session/future.bin'",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(raw, [0, 255, 7]);
        store.close().await;
        let second = runner.run().await.unwrap();
        assert_eq!(second.total_migrated(), first.total_migrated());
        let store = SqliteThreadStore::new(&database).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM session_events")
                .fetch_one(store.pool())
                .await
                .unwrap(),
            2
        );
        store.close().await;
    }

    #[tokio::test]
    async fn corrupt_import_is_never_published_and_can_be_retried_without_false_success() {
        let temp = tempfile::tempdir().unwrap();
        let (source, database) = fixture(temp.path());
        let goals = source.join("original-session/goals.jsonl");
        let original = fs::read(&goals).unwrap();
        fs::write(&goals, "{broken").unwrap();
        let runner = MigrationRunner::new(&source, &database)
            .with_backup(false)
            .with_delete_jsonl(true);
        assert!(runner.run().await.is_err());
        assert!(!database.exists());
        assert!(!source.with_extension("migrated").exists());
        fs::write(&goals, original).unwrap();
        runner.run().await.unwrap();
        let before = fs::read(&database).unwrap();
        fs::write(source.join("original-session/future.bin"), b"changed").unwrap();
        assert!(runner.run().await.is_err());
        assert_eq!(fs::read(&database).unwrap(), before);
        let unrelated = temp.path().join("unrelated.sqlite");
        let store = SqliteThreadStore::new(&unrelated).await.unwrap();
        store.close().await;
        assert!(
            MigrationRunner::new(&source, &unrelated)
                .run()
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn rollback_checks_backup_before_touching_live_paths_and_preserves_current_data() {
        let temp = tempfile::tempdir().unwrap();
        let (source, database) = fixture(temp.path());
        let runner = MigrationRunner::new(&source, &database);
        let report = runner.run().await.unwrap();
        let backup = report.backup_path.unwrap();
        let file = backup.join("original-session/future.bin");
        let original = fs::read(&file).unwrap();
        fs::write(&file, b"tampered").unwrap();
        let before = fs::read(&database).unwrap();
        assert!(runner.rollback(&backup).is_err());
        assert_eq!(fs::read(&database).unwrap(), before);
        let missing = temp.path().join("missing");
        assert!(runner.rollback(&missing).is_err());
        fs::write(&file, original).unwrap();
        fs::write(
            source.join("original-session/future.bin"),
            b"newer-live-data",
        )
        .unwrap();
        runner.rollback(&backup).unwrap();
        assert_eq!(
            fs::read(source.join("original-session/future.bin")).unwrap(),
            [0, 255, 7]
        );
        assert!(!database.exists());
        assert!(backup.is_dir());
        let saved = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("sessions.before-rollback-")
            })
            .unwrap();
        assert_eq!(
            fs::read(saved.join("original-session/future.bin")).unwrap(),
            b"newer-live-data"
        );
    }
}
