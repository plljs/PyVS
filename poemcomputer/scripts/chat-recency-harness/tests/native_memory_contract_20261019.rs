//! Exact production native CRUD functions; cloud embedding/vector seams are disabled.
//! This avoids the unrelated poem-agent Windows dylib export limit.
use poem_config::ResolvedSettingSourceKind;
use poem_db::sqlite_async::SqliteMemoryStore;
use poem_db::{
    MemoryAccessContext, MemoryEntry as PersistentMemoryEntry, MemoryExportBundle,
    MemoryImportPolicy, MemoryScope as PersistentMemoryScope, MemoryStore,
};
use poem_protocol::SessionId;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
#[derive(Debug)]
pub enum CliError {
    Config { reason: String },
    InvalidInput { reason: String },
    PermissionDenied,
}
impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config { reason } | Self::InvalidInput { reason } => f.write_str(reason),
            Self::PermissionDenied => f.write_str("write denied"),
        }
    }
}
struct RuntimeConfig {
    project: poem_config::ProjectConfig,
    settings_sources: Vec<poem_config::ResolvedSettingsSource>,
}
pub struct CliContext {
    workspace_root: PathBuf,
    allow_write: bool,
    config: BTreeMap<String, String>,
    agent_worker_name: Option<String>,
    runtime_config: RuntimeConfig,
    timeout: Duration,
}
const PERSISTENT_MEMORY_DATABASE: &str = "memory.sqlite";
struct MemoryAsyncRuntime {
    handle: tokio::runtime::Handle,
}
static MEMORY_ASYNC_RUNTIME: OnceLock<Result<MemoryAsyncRuntime, String>> = OnceLock::new();
struct EmbeddingConfig {
    model: String,
}
struct Client;
impl Client {
    fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, String> {
        panic!("native test must never invoke embedding")
    }
}
fn vector_config(_: &CliContext) -> Result<Option<()>, CliError> {
    Ok(None)
}
fn embedding_config(_: &CliContext) -> Result<Option<EmbeddingConfig>, CliError> {
    Ok(None)
}
fn embedding_client(_: &CliContext, _: &EmbeddingConfig) -> Result<(Client, String), CliError> {
    panic!("native test must never create embedding client")
}
fn drain_vector_jobs(_: &CliContext, _: &SessionId) -> Result<(), CliError> {
    Ok(())
}
include!(concat!(env!("OUT_DIR"), "/native_memory_production.rs"));
fn context(path: &Path) -> CliContext {
    let mut project = poem_config::ProjectConfig::default();
    project
        .legacy_extra
        .insert("memoryMode".into(), serde_json::json!("native"));
    project
        .legacy_extra
        .insert("memoryCrossSession".into(), serde_json::json!(false));
    CliContext {
        workspace_root: path.into(),
        allow_write: true,
        config: BTreeMap::new(),
        agent_worker_name: None,
        runtime_config: RuntimeConfig {
            project,
            settings_sources: Vec::new(),
        },
        timeout: Duration::from_secs(10),
    }
}
#[test]
fn native_sessions_with_same_key_keep_independent_authorized_records() {
    let root = tempfile::tempdir().unwrap();
    let c = context(root.path());
    let a = SessionId::new("a").unwrap();
    let b = SessionId::new("b").unwrap();
    save_persistent_memory(
        &c,
        &a,
        PersistentMemoryScope::Session,
        "key",
        "first",
        "test",
        None,
    )
    .unwrap();
    save_persistent_memory(
        &c,
        &b,
        PersistentMemoryScope::Session,
        "key",
        "second",
        "test",
        None,
    )
    .unwrap();
    assert_eq!(list_persistent_memories(&c, &a).unwrap()[0].value, "first");
    assert_eq!(list_persistent_memories(&c, &b).unwrap()[0].value, "second");
    assert!(
        load_persistent_memory_section(&c, &a)
            .unwrap()
            .unwrap()
            .contains("first")
    );
    assert!(
        !load_persistent_memory_section(&c, &a)
            .unwrap()
            .unwrap()
            .contains("second")
    );
    assert!(!root.path().join(".claude/memory").exists());
}
#[test]
fn native_expired_memory_is_not_recalled_or_materialized() {
    let root = tempfile::tempdir().unwrap();
    let c = context(root.path());
    let id = SessionId::new("expiry").unwrap();
    let mut entry = save_persistent_memory(
        &c,
        &id,
        PersistentMemoryScope::Session,
        "expired",
        "secret",
        "test",
        Some(Duration::from_secs(60)),
    )
    .unwrap();
    entry.expires_at = Some(chrono::Utc::now().timestamp() - 1);
    let path = persistent_memory_database_path(&c);
    run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            store.save_memory(entry).await?;
            Ok(())
        },
        c.timeout,
    )
    .unwrap();
    assert!(list_persistent_memories(&c, &id).unwrap().is_empty());
    assert!(!root.path().join(".claude/memory").exists());
}
#[test]
fn failed_native_save_leaves_no_markdown_fact() {
    let root = tempfile::tempdir().unwrap();
    let c = context(root.path());
    let path = persistent_memory_database_path(&c);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"bad sqlite").unwrap();
    assert!(
        save_persistent_memory(
            &c,
            &SessionId::new("failure").unwrap(),
            PersistentMemoryScope::Session,
            "key",
            "value",
            "test",
            None
        )
        .is_err()
    );
    assert!(!root.path().join(".claude/memory").exists());
}
#[test]
fn import_export_and_delete_share_canonical_identity() {
    let root = tempfile::tempdir().unwrap();
    let c = context(root.path());
    let id = SessionId::new("export").unwrap();
    save_persistent_memory(
        &c,
        &id,
        PersistentMemoryScope::Session,
        "key",
        "value",
        "test",
        None,
    )
    .unwrap();
    let bundle = export_persistent_memories(&c, &id).unwrap();
    assert_eq!(bundle.entries.len(), 1);
    assert!(delete_persistent_memory(&c, &id, "key", "test").unwrap());
    assert!(list_persistent_memories(&c, &id).unwrap().is_empty());
}
#[test]
fn first_user_settings_write_uses_shared_canonical_path() {
    let root = tempfile::tempdir().unwrap();
    let c = context(root.path());
    assert_eq!(
        writable_user_settings_path(&c),
        Some(poem_config::loader::user_settings_file_path())
    );
}
#[test]
fn generated_legacy_projection_is_distinguished_from_authored_files() {
    assert!(is_legacy_native_projection(Path::new(&format!(
        "poem-{}.md",
        "a".repeat(64)
    ))));
    assert!(!is_legacy_native_projection(Path::new("personal.md")));
}

#[test]
fn cowork_user_file_path_is_shared_by_cli_adapter() {
    if std::env::var("POEM_AUDIT_COWORK_CHILD").as_deref() == Ok("1") {
        let root = tempfile::tempdir().unwrap();
        let c = context(root.path());
        let path = poem_config::loader::user_settings_file_path();
        assert_eq!(path.file_name().unwrap(), "cowork_settings.json");
        assert_eq!(writable_user_settings_path(&c), Some(path));
        return;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "cowork_user_file_path_is_shared_by_cli_adapter"])
        .env("POEM_CODE_USE_COWORK_PLUGINS", "true")
        .env("POEM_AUDIT_COWORK_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn native_mutations_reject_read_only_context_without_creating_storage() {
    let root = tempfile::tempdir().unwrap();
    let mut c = context(root.path());
    c.allow_write = false;
    let id = SessionId::new("read-only").unwrap();
    assert!(matches!(
        save_persistent_memory(
            &c,
            &id,
            PersistentMemoryScope::Session,
            "key",
            "value",
            "test",
            None
        ),
        Err(CliError::PermissionDenied)
    ));
    assert!(matches!(
        delete_persistent_memory(&c, &id, "key", "test"),
        Err(CliError::PermissionDenied)
    ));
    assert!(!persistent_memory_database_path(&c).exists());
}
