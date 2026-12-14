//! MemOS SQLite typed facade.
//!
//! This module delegates to poem-db's typed storage API. It does not expose SQL or
//! duplicate persistence rules; authorization, tombstones, versions, and import
//! policies remain owned by SqliteMemoryStore.

use poem_db::sqlite_async::SqliteMemoryStore;
use poem_db::{
    DatabaseError, DatabaseResult, MemoryAccessContext, MemoryEntry, MemoryExportBundle,
    MemoryImportPolicy, MemoryScope, MemoryStore,
};
use poem_protocol::SessionId;
use std::path::Path;

/// MemOS SQLite typed facade.
pub struct MemosSqliteApi {
    store: SqliteMemoryStore,
}

/// Compatibility alias for the MemOS capitalization.
pub type MemOSSqliteApi = MemosSqliteApi;

/// Semantic alias for callers focused on memory operations.
pub type MemosSqliteMemoryApi = MemosSqliteApi;

impl MemosSqliteApi {
    /// Opens or creates a MemOS SQLite database and initializes its schema.
    pub async fn new(db_path: impl AsRef<Path>) -> DatabaseResult<Self> {
        Ok(Self {
            store: SqliteMemoryStore::new(db_path).await?,
        })
    }

    /// Returns the underlying typed store for advanced MemOS operations.
    pub fn store(&self) -> &SqliteMemoryStore {
        &self.store
    }

    /// Ensures that a session-owned memory has a canonical session row.
    pub async fn ensure_session(
        &self,
        session_id: &SessionId,
        workspace: impl AsRef<Path>,
    ) -> DatabaseResult<()> {
        self.store
            .ensure_session(session_id, workspace.as_ref())
            .await
    }

    /// Saves or updates one typed memory entry.
    pub async fn save(&self, memory: MemoryEntry) -> DatabaseResult<()> {
        self.store.save_memory(memory).await
    }

    /// Reads one memory by session and key.
    pub async fn read(
        &self,
        session_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        self.store.read_memory(session_id, key).await
    }

    /// Lists active memories for a session.
    pub async fn list(&self, session_id: &SessionId) -> DatabaseResult<Vec<MemoryEntry>> {
        self.store.list_memories(session_id).await
    }

    /// Lists active memories by scope.
    pub async fn list_by_scope(&self, scope: MemoryScope) -> DatabaseResult<Vec<MemoryEntry>> {
        self.store.list_memories_by_scope(scope).await
    }

    /// Deletes one memory.
    pub async fn delete(&self, session_id: &SessionId, key: &str) -> DatabaseResult<()> {
        self.store.delete_memory(session_id, key).await
    }

    /// Removes expired memories and returns the number removed.
    pub async fn clear_expired(&self) -> DatabaseResult<u64> {
        self.store.clear_expired().await
    }

    /// Reads one memory after applying the MemOS ACL boundary.
    pub async fn read_authorized(
        &self,
        access: &MemoryAccessContext,
        session_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        self.store
            .read_memory_authorized(access, session_id, key)
            .await
    }

    /// Lists active memories visible to the access context.
    pub async fn list_authorized(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        self.store.list_memories_authorized(access).await
    }

    /// Creates a tombstone with operator and reason metadata.
    pub async fn tombstone(
        &self,
        access: &MemoryAccessContext,
        session_id: &SessionId,
        key: &str,
        reason: &str,
    ) -> DatabaseResult<bool> {
        self.store
            .tombstone_memory(access, session_id, key, reason)
            .await
    }

    /// Exports the MemOS bundle visible to the access context.
    pub async fn export(&self, access: &MemoryAccessContext) -> DatabaseResult<MemoryExportBundle> {
        self.store.export_memories(access).await
    }

    /// Imports a MemOS bundle under an explicit cross-workspace policy.
    pub async fn import(
        &self,
        access: &MemoryAccessContext,
        bundle: MemoryExportBundle,
        policy: MemoryImportPolicy,
    ) -> DatabaseResult<u64> {
        self.store.import_memories(access, bundle, policy).await
    }
}

impl AsRef<SqliteMemoryStore> for MemosSqliteApi {
    fn as_ref(&self) -> &SqliteMemoryStore {
        &self.store
    }
}

impl From<SqliteMemoryStore> for MemosSqliteApi {
    fn from(store: SqliteMemoryStore) -> Self {
        Self { store }
    }
}

/// Convenience result alias for facade consumers.
pub type MemosSqliteResult<T> = Result<T, DatabaseError>;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn delegates_typed_memory_lifecycle() {
        let directory = tempdir().expect("temp directory");
        let api = MemosSqliteApi::new(directory.path().join("memos.db"))
            .await
            .expect("sqlite facade");
        let session = SessionId::new("session-test").expect("session id");
        api.ensure_session(&session, directory.path())
            .await
            .expect("session row");

        let memory = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "language".to_string(),
            "Rust".to_string(),
        );
        api.save(memory.clone()).await.expect("save memory");
        assert_eq!(
            api.read(&session, "language").await.expect("read"),
            Some(memory)
        );
        assert_eq!(api.list(&session).await.expect("list").len(), 1);
        api.delete(&session, "language").await.expect("delete");
        assert!(
            api.read(&session, "language")
                .await
                .expect("read after delete")
                .is_none()
        );
    }

    #[tokio::test]
    async fn exposes_authorized_and_exported_memory_types() {
        let directory = tempdir().expect("temp directory");
        let api = MemosSqliteApi::new(directory.path().join("memos.db"))
            .await
            .expect("sqlite facade");
        let session = SessionId::new("session-test").expect("session id");
        api.ensure_session(&session, directory.path())
            .await
            .expect("session row");
        let access = MemoryAccessContext::for_session("workspace", &session, None, None);
        api.save(
            MemoryEntry::new(
                session.clone(),
                MemoryScope::Session,
                "editor".to_string(),
                "vim".to_string(),
            )
            .with_source("test"),
        )
        .await
        .expect("save memory");

        assert_eq!(
            api.list_authorized(&access)
                .await
                .expect("authorized list")
                .len(),
            1
        );
        let bundle = api.export(&access).await.expect("export");
        assert_eq!(bundle.entries.len(), 1);
        assert_eq!(bundle.schema_version, MemoryExportBundle::SCHEMA_VERSION);
    }
}
