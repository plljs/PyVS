//! Native SQLite user/cube manager. Memory-domain roles never imply system permissions.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum UserRole {
    Root,
    Admin,
    User,
    Guest,
}
impl UserRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Root => "ROOT",
            Self::Admin => "ADMIN",
            Self::User => "USER",
            Self::Guest => "GUEST",
        }
    }
}
pub(crate) async fn initialize(pool: &SqlitePool) -> DatabaseResult<()> {
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS memos_users (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,user_name TEXT NOT NULL,role TEXT NOT NULL CHECK(role IN ('ROOT','ADMIN','USER','GUEST')),
      created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,is_active INTEGER NOT NULL DEFAULT 1,
      PRIMARY KEY(workspace,user_id),UNIQUE(workspace,user_name));
      CREATE TABLE IF NOT EXISTS memos_cubes (
      workspace TEXT NOT NULL,cube_id TEXT NOT NULL,cube_name TEXT NOT NULL,cube_path TEXT,owner_id TEXT NOT NULL,
      created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,is_active INTEGER NOT NULL DEFAULT 1,
      PRIMARY KEY(workspace,cube_id),FOREIGN KEY(workspace,owner_id) REFERENCES memos_users(workspace,user_id) ON DELETE CASCADE);
      CREATE TABLE IF NOT EXISTS memos_user_cubes (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,created_at INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id),
      FOREIGN KEY(workspace,user_id) REFERENCES memos_users(workspace,user_id) ON DELETE CASCADE,
      FOREIGN KEY(workspace,cube_id) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE);
      CREATE TABLE IF NOT EXISTS memos_user_configs (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,payload TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id),FOREIGN KEY(workspace,user_id) REFERENCES memos_users(workspace,user_id) ON DELETE CASCADE);")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn workspace_initialization_is_repeatable_and_preserves_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("init").unwrap();
        let root =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.initialize_memos_workspace(&root).await.unwrap();
        store.initialize_memos_workspace(&root).await.unwrap();
        assert_eq!(store.list_memos_users(&root).await.unwrap().len(), 1);
        assert_eq!(
            store.memos_user(&root, "root").await.unwrap().unwrap().role,
            "ROOT"
        );
        assert!(
            store
                .memos_event_log_cube(&root, "workspace")
                .await
                .unwrap()
                .is_some()
        );
        store
            .create_memos_user(&root, "alice", "Alice", UserRole::User)
            .await
            .unwrap();
        let mut alice = root.clone();
        alice.user_id = Some("alice".into());
        assert!(store.initialize_memos_workspace(&alice).await.is_err());
        store
            .grant_memos_cube(&root, "workspace", "alice")
            .await
            .unwrap();
        store.initialize_memos_workspace(&alice).await.unwrap();
        store
            .revoke_memos_cube(&root, "workspace", "alice")
            .await
            .unwrap();
        assert!(store.initialize_memos_workspace(&alice).await.is_err());
        let mut unknown = root.clone();
        unknown.user_id = Some("unknown".into());
        assert!(store.initialize_memos_workspace(&unknown).await.is_err());
        assert!(store.memos_user(&root, "unknown").await.unwrap().is_none());
        let reopened = SqliteMemoryStore::new(&path).await.unwrap();
        reopened.initialize_memos_workspace(&root).await.unwrap();
        assert!(reopened.initialize_memos_workspace(&alice).await.is_err());
        sqlx::query("UPDATE memos_cubes SET is_active=0 WHERE workspace='workspace'")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(store.initialize_memos_workspace(&root).await.is_err());
    }

    #[tokio::test]
    async fn event_log_empty_workspace_is_not_an_authorization_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("log-read").unwrap();
        let root =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        assert!(
            store
                .memos_event_log_cube(&root, "workspace")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !store.validate_memos_user(&root, "root").await.unwrap(),
            "a read must not register an administrator"
        );
        store.ensure_memos_identity(&root).await.unwrap();
        assert!(
            store
                .memos_event_log_cube(&root, "workspace")
                .await
                .unwrap()
                .is_none()
        );
        store
            .create_memos_cube(&root, "workspace", "Workspace", None)
            .await
            .unwrap();
        assert!(
            store
                .memos_event_log_cube(&root, "workspace")
                .await
                .unwrap()
                .is_some()
        );
        let mut unknown = root.clone();
        unknown.user_id = Some("unknown".into());
        assert!(
            store
                .memos_event_log_cube(&unknown, "workspace")
                .await
                .is_err()
        );
        store
            .create_memos_user(&root, "alice", "Alice", UserRole::User)
            .await
            .unwrap();
        let mut alice = root.clone();
        alice.user_id = Some("alice".into());
        assert!(
            store
                .memos_event_log_cube(&alice, "workspace")
                .await
                .is_err()
        );
        store
            .grant_memos_cube(&root, "workspace", "alice")
            .await
            .unwrap();
        assert!(
            store
                .memos_event_log_cube(&alice, "workspace")
                .await
                .unwrap()
                .is_some()
        );
        store
            .revoke_memos_cube(&root, "workspace", "alice")
            .await
            .unwrap();
        assert!(
            store
                .memos_event_log_cube(&alice, "workspace")
                .await
                .is_err()
        );
        store.delete_memos_user(&root, "alice").await.unwrap();
        assert!(
            store
                .memos_event_log_cube(&alice, "workspace")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn registry_persists_roles_and_cube_membership_without_implicit_promotion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("users").unwrap();
        let root = MemoryAccessContext::for_session("one", &session, Some("root".into()), None);
        store.ensure_memos_identity(&root).await.unwrap();
        assert!(!root.system);
        assert_eq!(
            store.memos_user(&root, "root").await.unwrap().unwrap().role,
            "ROOT"
        );
        store
            .create_memos_user(&root, "alice", "Alice", UserRole::User)
            .await
            .unwrap();
        store
            .create_memos_user(&root, "admin", "Admin", UserRole::Admin)
            .await
            .unwrap();
        assert_eq!(store.list_memos_users(&root).await.unwrap().len(), 3);
        store
            .create_memos_user_with_config(
                &root,
                "bob",
                "Bob",
                UserRole::User,
                &serde_json::json!({"user_id":"bob","top_k":5}),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .memos_user_config(&root, "bob")
                .await
                .unwrap()
                .unwrap()["top_k"],
            5
        );
        assert!(
            store
                .create_memos_user_with_config(
                    &root,
                    "invalid",
                    "Invalid",
                    UserRole::User,
                    &serde_json::json!({"user_id":"bob"})
                )
                .await
                .is_err()
        );
        assert!(store.memos_user(&root, "invalid").await.unwrap().is_none());
        assert!(
            store
                .create_memos_user_with_config(
                    &root,
                    "duplicate",
                    "Alice",
                    UserRole::User,
                    &serde_json::json!({})
                )
                .await
                .is_err()
        );
        assert!(
            store
                .memos_user(&root, "duplicate")
                .await
                .unwrap()
                .is_none()
        );
        sqlx::raw_sql("CREATE TRIGGER test_config_failure BEFORE INSERT ON memos_user_configs WHEN NEW.user_id='rollback' BEGIN SELECT RAISE(ABORT,'injected persistence failure'); END;")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .create_memos_user_with_config(
                    &root,
                    "rollback",
                    "Rollback",
                    UserRole::User,
                    &serde_json::json!({})
                )
                .await
                .is_err()
        );
        assert!(store.memos_user(&root, "rollback").await.unwrap().is_none());
        store
            .create_memos_cube(&root, "cube", "Notes", None)
            .await
            .unwrap();
        let mut alice = root.clone();
        alice.user_id = Some("alice".into());
        assert!(!store.memos_cube_access(&alice, "cube").await.unwrap());
        assert!(store.list_memos_users(&alice).await.is_err());
        assert!(
            store
                .memos_user_by_name(&alice, "Admin")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .memos_user_by_name(&alice, "Alice")
                .await
                .unwrap()
                .unwrap()
                .user_id,
            "alice"
        );
        store
            .grant_memos_cube(&root, "cube", "alice")
            .await
            .unwrap();
        assert!(store.memos_cube_access(&alice, "cube").await.unwrap());
        assert_eq!(store.memos_cubes(&alice).await.unwrap().len(), 1);
        assert!(
            !store
                .revoke_memos_cube(&root, "cube", "root")
                .await
                .unwrap()
        );
        store.save_memos_user_config(&alice,"alice",&serde_json::json!({"nested":{"created_at":"2024-01-01T00:00:00Z"},"extensions":[1,2]})).await.unwrap();
        assert!(
            store
                .save_memos_user_config(&alice, "root", &serde_json::json!({}))
                .await
                .is_err()
        );
        assert!(
            store
                .save_memos_user_config(&alice, "alice", &serde_json::json!([]))
                .await
                .is_err()
        );
        assert!(
            store
                .save_memos_user_config(&alice, "alice", &serde_json::json!({"user_id":"root"}))
                .await
                .is_err()
        );
        assert_eq!(
            store
                .list_memos_user_configs(&alice, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .list_memos_user_configs(&root, 10)
                .await
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store.list_memos_user_configs(&root, 1).await.unwrap().len(),
            1
        );
        assert!(store.list_memos_user_configs(&root, 0).await.is_err());
        assert!(
            store
                .create_memos_user(&alice, "evil", "Evil", UserRole::Root)
                .await
                .is_err()
        );
        assert!(
            store
                .grant_memos_cube(&alice, "cube", "admin")
                .await
                .is_err()
        );
        let mut admin = root.clone();
        admin.user_id = Some("admin".into());
        assert!(
            store
                .create_memos_user(&admin, "evil", "Evil", UserRole::Root)
                .await
                .is_err()
        );
        let mut unknown = root.clone();
        unknown.user_id = Some("unknown".into());
        assert!(store.ensure_memos_identity(&unknown).await.is_err());
        assert!(
            store
                .create_memos_user(&root, "bob", "Alice", UserRole::User)
                .await
                .is_err()
        );
        let mut foreign = alice.clone();
        foreign.workspace_id = "two".into();
        assert!(store.memos_cube_access(&foreign, "cube").await.is_err());
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert!(store.memos_cube_access(&alice, "cube").await.unwrap());
        assert_eq!(
            store
                .memos_user_config(&alice, "alice")
                .await
                .unwrap()
                .unwrap()["extensions"],
            serde_json::json!([1, 2])
        );
        assert!(
            store
                .revoke_memos_cube(&root, "cube", "alice")
                .await
                .unwrap()
        );
        assert!(!store.memos_cube_access(&alice, "cube").await.unwrap());
        assert!(store.delete_memos_user(&alice, "admin").await.is_err());
        assert!(!store.delete_memos_user(&root, "root").await.unwrap());
        assert!(store.delete_memos_user(&root, "alice").await.unwrap());
        assert!(!store.validate_memos_user(&alice, "alice").await.unwrap());
        assert!(store.memos_user_config(&alice, "alice").await.is_err());
        assert!(
            store
                .grant_memos_cube(&root, "cube", "alice")
                .await
                .is_err()
        );
        assert!(store.delete_memos_cube(&root, "cube").await.unwrap());
        assert!(!store.memos_cube_access(&root, "cube").await.unwrap());
    }
}
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct User {
    pub user_id: String,
    pub user_name: String,
    pub role: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub is_active: bool,
}
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Cube {
    pub cube_id: String,
    pub cube_name: String,
    pub cube_path: Option<String>,
    pub owner_id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub is_active: bool,
}
fn denied() -> DatabaseError {
    DatabaseError::InvalidInput("memory user/cube access denied".into())
}
impl SqliteMemoryStore {
    /// Idempotent setup for an explicitly enabled local MemOS workspace.
    /// All registry/cube/view changes commit together; existing ACLs are never reset.
    pub async fn initialize_memos_workspace(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .filter(|id| !id.trim().is_empty() && !id.chars().any(char::is_control))
            .ok_or_else(denied)?;
        let cube = &access.workspace_id;
        if cube.trim().is_empty() || cube.chars().any(char::is_control) {
            return Err(denied());
        }
        let now = chrono::Utc::now().timestamp();
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        sqlx::query("INSERT INTO memos_users(workspace,user_id,user_name,role,created_at,updated_at) SELECT ?,?,?,'ROOT',?,? WHERE NOT EXISTS(SELECT 1 FROM memos_users WHERE workspace=?) ON CONFLICT(workspace,user_id) DO NOTHING")
            .bind(cube).bind(user).bind(user).bind(now).bind(now).bind(cube).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1",
        )
        .bind(cube)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        let role = role.ok_or_else(denied)?;
        if role != "GUEST" {
            sqlx::query("INSERT INTO memos_cubes(workspace,cube_id,cube_name,owner_id,created_at,updated_at) VALUES(?,?,?,?,?,?) ON CONFLICT(workspace,cube_id) DO NOTHING")
                .bind(cube).bind(cube).bind(cube).bind(user).bind(now).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        let allowed: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM memos_cubes c WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (? OR c.owner_id=? OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=?)))")
            .bind(cube).bind(cube).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(user).bind(user).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed == 0 {
            return Err(denied());
        }
        sqlx::query("INSERT INTO memos_user_cubes(workspace,user_id,cube_id,created_at) SELECT workspace,owner_id,cube_id,? FROM memos_cubes WHERE workspace=? AND cube_id=? AND owner_id=? ON CONFLICT DO NOTHING")
            .bind(now).bind(cube).bind(cube).bind(user).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("INSERT INTO memos_cube_registrations(workspace,user_id,cube_id,source,registered_at) VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(cube).bind(user).bind(cube).bind(cube).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }

    /// Read-only event inventory: an uninitialized workspace has no log to read.
    /// Existing identities/cubes still require the normal authorization checks.
    pub async fn memos_event_log_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<Option<Cube>> {
        if access
            .user_id
            .as_deref()
            .is_none_or(|user| user.trim().is_empty())
        {
            return Err(denied());
        }
        let (users, cubes, events): (i64, i64, i64) = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM memos_users WHERE workspace=?), EXISTS(SELECT 1 FROM memos_cubes WHERE workspace=? AND cube_id=?), EXISTS(SELECT 1 FROM memos_event_logs WHERE workspace=? AND cube_id=?)"
        ).bind(&access.workspace_id).bind(&access.workspace_id).bind(cube)
            .bind(&access.workspace_id).bind(cube).fetch_one(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        if users == 0 && cubes == 0 && events == 0 {
            return Ok(None);
        }
        // Unknown or disabled users in an existing registry must not be
        // silently registered/promoted by opening the log panel.
        self.memos_role(access).await?;
        if cubes == 0 && events == 0 {
            return Ok(None);
        }
        if !self.memos_cube_access(access, cube).await? {
            return Err(denied());
        }
        self.memos_cube(access, cube).await
    }

    /// Single-user desktop bootstrap. Existing registries never promote unknown identities.
    pub async fn ensure_memos_identity(&self, access: &MemoryAccessContext) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(denied)?;
        let now = chrono::Utc::now().timestamp();
        sqlx::query("INSERT INTO memos_users(workspace,user_id,user_name,role,created_at,updated_at) SELECT ?,?,?,'ROOT',?,? WHERE NOT EXISTS(SELECT 1 FROM memos_users WHERE workspace=?) ON CONFLICT(workspace,user_id) DO NOTHING")
            .bind(&access.workspace_id).bind(user).bind(user).bind(now).bind(now).bind(&access.workspace_id).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        if !self.validate_memos_user(access, user).await? {
            return Err(denied());
        }
        Ok(())
    }
    pub async fn validate_memos_user(
        &self,
        access: &MemoryAccessContext,
        user: &str,
    ) -> DatabaseResult<bool> {
        if !access.system && access.user_id.as_deref() != Some(user) {
            return Err(denied());
        }
        Ok(sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .fetch_one(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?
            > 0)
    }
    async fn memos_role(&self, access: &MemoryAccessContext) -> DatabaseResult<String> {
        if access.system {
            return Ok("ROOT".into());
        }
        sqlx::query_scalar(
            "SELECT role FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1",
        )
        .bind(&access.workspace_id)
        .bind(&access.user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?
        .ok_or_else(denied)
    }
    pub async fn create_memos_user(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        name: &str,
        role: UserRole,
    ) -> DatabaseResult<()> {
        let caller = self.memos_role(access).await?;
        if !matches!(caller.as_str(), "ROOT" | "ADMIN")
            || (role == UserRole::Root && caller != "ROOT")
            || user.is_empty()
            || name.is_empty()
        {
            return Err(denied());
        }
        let now = chrono::Utc::now().timestamp();
        sqlx::query("INSERT INTO memos_users(workspace,user_id,user_name,role,created_at,updated_at) VALUES(?,?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(name).bind(role.as_str()).bind(now).bind(now).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    pub async fn memos_user(
        &self,
        access: &MemoryAccessContext,
        user: &str,
    ) -> DatabaseResult<Option<User>> {
        let role = self.memos_role(access).await?;
        if access.user_id.as_deref() != Some(user) && !matches!(role.as_str(), "ROOT" | "ADMIN") {
            return Err(denied());
        }
        sqlx::query_as("SELECT user_id,user_name,role,created_at,updated_at,is_active FROM memos_users WHERE workspace=? AND user_id=?")
            .bind(&access.workspace_id).bind(user).fetch_optional(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn create_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        name: &str,
        path: Option<&str>,
    ) -> DatabaseResult<()> {
        let role = self.memos_role(access).await?;
        if role == "GUEST" || cube.is_empty() || name.is_empty() {
            return Err(denied());
        }
        let owner = access.user_id.as_deref().ok_or_else(denied)?;
        let now = chrono::Utc::now().timestamp();
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("INSERT INTO memos_cubes(workspace,cube_id,cube_name,cube_path,owner_id,created_at,updated_at) VALUES(?,?,?,?,?,?,?)")
            .bind(&access.workspace_id).bind(cube).bind(name).bind(path).bind(owner).bind(now).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query(
            "INSERT INTO memos_user_cubes(workspace,user_id,cube_id,created_at) VALUES(?,?,?,?)",
        )
        .bind(&access.workspace_id)
        .bind(owner)
        .bind(cube)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    /// Distinguish a legacy unregistered Cube from a registered Cube whose
    /// access was revoked or whose lifecycle is inactive. Existence never grants access.
    pub async fn memos_cube_is_registered(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<bool> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes WHERE workspace=? AND cube_id=?")
                .bind(&access.workspace_id)
                .bind(cube)
                .fetch_one(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?;
        Ok(count > 0)
    }
    pub async fn memos_cube_access(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<bool> {
        let role = self.memos_role(access).await?;
        let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (? OR c.owner_id=? OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=?))")
            .bind(&access.workspace_id).bind(cube).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(&access.user_id).bind(&access.user_id).fetch_one(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(count > 0)
    }
    pub async fn grant_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        user: &str,
    ) -> DatabaseResult<()> {
        let role = self.memos_role(access).await?;
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT owner_id FROM memos_cubes WHERE workspace=? AND cube_id=? AND is_active=1",
        )
        .bind(&access.workspace_id)
        .bind(cube)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if owner.is_none()
            || (!matches!(role.as_str(), "ROOT" | "ADMIN")
                && owner.as_deref() != access.user_id.as_deref())
        {
            return Err(denied());
        }
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .fetch_one(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if active == 0 {
            return Err(denied());
        }
        sqlx::query("INSERT INTO memos_user_cubes(workspace,user_id,cube_id,created_at) VALUES(?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(chrono::Utc::now().timestamp()).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    pub async fn revoke_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        user: &str,
    ) -> DatabaseResult<bool> {
        let role = self.memos_role(access).await?;
        let owner: Option<String> =
            sqlx::query_scalar("SELECT owner_id FROM memos_cubes WHERE workspace=? AND cube_id=?")
                .bind(&access.workspace_id)
                .bind(cube)
                .fetch_optional(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?;
        let Some(owner) = owner else {
            return Ok(false);
        };
        if !matches!(role.as_str(), "ROOT" | "ADMIN")
            && Some(owner.as_str()) != access.user_id.as_deref()
        {
            return Err(denied());
        }
        if owner == user {
            return Ok(false);
        }
        sqlx::query("DELETE FROM memos_user_cubes WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id)
            .bind(user)
            .bind(cube)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    pub async fn delete_memos_user(
        &self,
        access: &MemoryAccessContext,
        user: &str,
    ) -> DatabaseResult<bool> {
        if !matches!(self.memos_role(access).await?.as_str(), "ROOT" | "ADMIN") {
            return Err(denied());
        }
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        let changed=sqlx::query("UPDATE memos_users SET is_active=0,updated_at=? WHERE workspace=? AND user_id=? AND role!='ROOT'")
            .bind(chrono::Utc::now().timestamp()).bind(&access.workspace_id).bind(user).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()>0;
        if changed {
            sqlx::query("DELETE FROM memos_user_configs WHERE workspace=? AND user_id=?")
                .bind(&access.workspace_id)
                .bind(user)
                .execute(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(changed)
    }
    pub async fn delete_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<bool> {
        let role = self.memos_role(access).await?;
        let changed=sqlx::query("UPDATE memos_cubes SET is_active=0,updated_at=? WHERE workspace=? AND cube_id=? AND (? OR owner_id=?)")
            .bind(chrono::Utc::now().timestamp()).bind(&access.workspace_id).bind(cube).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(&access.user_id)
            .execute(&self.pool).await.map_err(DatabaseError::Sqlite)?.rows_affected()>0;
        Ok(changed)
    }
    pub async fn memos_cubes(&self, access: &MemoryAccessContext) -> DatabaseResult<Vec<Cube>> {
        let role = self.memos_role(access).await?;
        sqlx::query_as("SELECT cube_id,cube_name,cube_path,owner_id,created_at,updated_at,is_active FROM memos_cubes c WHERE c.workspace=? AND c.is_active=1 AND (? OR c.owner_id=? OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=?)) ORDER BY created_at,cube_id")
            .bind(&access.workspace_id).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(&access.user_id).bind(&access.user_id).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn save_memos_user_config(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        config: &serde_json::Value,
    ) -> DatabaseResult<()> {
        if !config.is_object() {
            return Err(DatabaseError::InvalidInput(
                "MOS config must be an object".into(),
            ));
        }
        if config
            .get("user_id")
            .is_some_and(|id| id.as_str() != Some(user))
        {
            return Err(DatabaseError::InvalidInput(
                "MOS config user identity mismatch".into(),
            ));
        }
        if !self
            .memos_user(access, user)
            .await?
            .is_some_and(|user| user.is_active)
        {
            return Err(denied());
        }
        let now = chrono::Utc::now().timestamp();
        sqlx::query("INSERT INTO memos_user_configs(workspace,user_id,payload,created_at,updated_at) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id) DO UPDATE SET payload=excluded.payload,updated_at=excluded.updated_at")
            .bind(&access.workspace_id).bind(user).bind(config.to_string()).bind(now).bind(now).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    pub async fn memos_user_config(
        &self,
        access: &MemoryAccessContext,
        user: &str,
    ) -> DatabaseResult<Option<serde_json::Value>> {
        if !self
            .memos_user(access, user)
            .await?
            .is_some_and(|user| user.is_active)
        {
            return Err(denied());
        }
        let payload: Option<String> = sqlx::query_scalar(
            "SELECT payload FROM memos_user_configs WHERE workspace=? AND user_id=?",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        payload
            .map(|text| {
                serde_json::from_str(&text)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt MOS config".into()))
            })
            .transpose()
    }
    pub async fn list_memos_users(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<User>> {
        if !matches!(self.memos_role(access).await?.as_str(), "ROOT" | "ADMIN") {
            return Err(denied());
        }
        sqlx::query_as("SELECT user_id,user_name,role,created_at,updated_at,is_active FROM memos_users WHERE workspace=? ORDER BY created_at,user_id")
            .bind(&access.workspace_id).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn memos_user_by_name(
        &self,
        access: &MemoryAccessContext,
        name: &str,
    ) -> DatabaseResult<Option<User>> {
        let role = self.memos_role(access).await?;
        sqlx::query_as("SELECT user_id,user_name,role,created_at,updated_at,is_active FROM memos_users WHERE workspace=? AND user_name=? AND (? OR user_id=?)")
            .bind(&access.workspace_id).bind(name).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(&access.user_id).fetch_optional(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn delete_memos_user_config(
        &self,
        access: &MemoryAccessContext,
        user: &str,
    ) -> DatabaseResult<bool> {
        if self.memos_user(access, user).await?.is_none() {
            return Ok(false);
        }
        Ok(
            sqlx::query("DELETE FROM memos_user_configs WHERE workspace=? AND user_id=?")
                .bind(&access.workspace_id)
                .bind(user)
                .execute(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?
                .rows_affected()
                > 0,
        )
    }
    pub async fn memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<Option<Cube>> {
        if !self.memos_cube_access(access, cube).await? {
            return Ok(None);
        }
        sqlx::query_as("SELECT cube_id,cube_name,cube_path,owner_id,created_at,updated_at,is_active FROM memos_cubes WHERE workspace=? AND cube_id=?")
            .bind(&access.workspace_id).bind(cube).fetch_optional(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    /// Unlike upstream's two commits, creation and configuration are one atomic operation.
    pub async fn create_memos_user_with_config(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        name: &str,
        role: UserRole,
        config: &serde_json::Value,
    ) -> DatabaseResult<()> {
        let caller = self.memos_role(access).await?;
        if !matches!(caller.as_str(), "ROOT" | "ADMIN")
            || (role == UserRole::Root && caller != "ROOT")
            || user.is_empty()
            || name.is_empty()
        {
            return Err(denied());
        }
        if !config.is_object()
            || config
                .get("user_id")
                .is_some_and(|id| id.as_str() != Some(user))
        {
            return Err(DatabaseError::InvalidInput(
                "invalid MOS config or user identity".into(),
            ));
        }
        let now = chrono::Utc::now().timestamp();
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("INSERT INTO memos_users(workspace,user_id,user_name,role,created_at,updated_at) VALUES(?,?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(name).bind(role.as_str()).bind(now).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("INSERT INTO memos_user_configs(workspace,user_id,payload,created_at,updated_at) VALUES(?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(config.to_string()).bind(now).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub async fn list_memos_user_configs(
        &self,
        access: &MemoryAccessContext,
        limit: u32,
    ) -> DatabaseResult<std::collections::BTreeMap<String, serde_json::Value>> {
        if limit == 0 || limit > 10000 {
            return Err(DatabaseError::InvalidInput(
                "invalid MOS config list limit".into(),
            ));
        }
        let role = self.memos_role(access).await?;
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT c.user_id,c.payload FROM memos_user_configs c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=c.user_id WHERE c.workspace=? AND u.is_active=1 AND (? OR c.user_id=?) ORDER BY c.created_at,c.user_id LIMIT ?")
            .bind(&access.workspace_id).bind(matches!(role.as_str(),"ROOT"|"ADMIN")).bind(&access.user_id).bind(limit).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        rows.into_iter()
            .map(|(user, text)| {
                serde_json::from_str(&text)
                    .map(|value| (user, value))
                    .map_err(|_| DatabaseError::InvalidInput("corrupt MOS config".into()))
            })
            .collect()
    }
}
