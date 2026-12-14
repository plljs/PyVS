//! Persistent per-user loaded cube views, separate from cube ownership and ACLs.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use serde::Serialize;

pub(crate) async fn initialize(pool: &sqlx::SqlitePool) -> DatabaseResult<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS memos_cube_registrations (
        workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,source TEXT NOT NULL,registered_at INTEGER NOT NULL,
        PRIMARY KEY(workspace,user_id,cube_id),
        FOREIGN KEY(workspace,user_id) REFERENCES memos_users(workspace,user_id) ON DELETE CASCADE,
        FOREIGN KEY(workspace,cube_id) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE)")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    sqlx::query("CREATE TABLE IF NOT EXISTS memos_cube_aliases (
        workspace TEXT NOT NULL,user_id TEXT NOT NULL,alias TEXT NOT NULL,cube_id TEXT NOT NULL,registered_at INTEGER NOT NULL,
        PRIMARY KEY(workspace,user_id,alias),
        FOREIGN KEY(workspace,user_id) REFERENCES memos_users(workspace,user_id) ON DELETE CASCADE,
        FOREIGN KEY(workspace,cube_id) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE)")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn aliases_preserve_identity_and_recheck_access_after_reopen_and_revocation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("aliases.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("aliases").unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        store.ensure_memos_identity(&alice).await.unwrap();
        store
            .create_memos_user(&alice, "bob", "Bob", crate::memos_users::UserRole::User)
            .await
            .unwrap();
        store
            .create_and_register_owned_memos_cube(&alice, "one")
            .await
            .unwrap();
        store
            .create_and_register_owned_memos_cube(&alice, "two")
            .await
            .unwrap();
        assert!(
            store
                .register_memos_cube_alias(&bob, "one", "shared")
                .await
                .is_err()
        );
        assert!(
            store
                .register_memos_cube_alias(&alice, "one", "two")
                .await
                .is_err()
        );
        assert!(
            store
                .register_memos_cube_alias(&alice, "one", "bad\nname")
                .await
                .is_err()
        );
        store
            .register_memos_cube_alias(&alice, "one", "cube_alice")
            .await
            .unwrap();
        store
            .register_memos_cube_alias(&alice, "one", "cube_alice")
            .await
            .unwrap();
        assert!(
            store
                .register_memos_cube_alias(&alice, "two", "cube_alice")
                .await
                .is_err()
        );
        assert_eq!(
            store.memos_cube_aliases(&alice).await.unwrap()[0].cube_id,
            "one"
        );
        store.grant_memos_cube(&alice, "one", "bob").await.unwrap();
        store
            .register_memos_cube_alias(&bob, "one", "cube_alice")
            .await
            .unwrap();
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(store.memos_cube_aliases(&bob).await.unwrap().len(), 1);
        store.revoke_memos_cube(&alice, "one", "bob").await.unwrap();
        assert!(store.memos_cube_aliases(&bob).await.unwrap().is_empty());
        assert!(
            store
                .register_memos_cube_alias(&bob, "one", "cube_alice")
                .await
                .is_err()
        );
        assert!(
            store
                .unregister_memos_cube_alias(&bob, "cube_alice")
                .await
                .unwrap()
        );
        assert_eq!(store.memos_cube_aliases(&alice).await.unwrap().len(), 1);
        assert!(
            store
                .unregister_memos_cube_alias(&alice, "cube_alice")
                .await
                .unwrap()
        );
        assert!(store.memos_cube_access(&alice, "one").await.unwrap());
    }
    #[tokio::test]
    async fn owned_creation_registration_is_atomic_idempotent_and_cannot_adopt_foreign_cubes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("registry.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("atomic-registration").unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        store.ensure_memos_identity(&alice).await.unwrap();
        store
            .create_memos_user(&alice, "bob", "Bob", crate::memos_users::UserRole::User)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER reject_view BEFORE INSERT ON memos_cube_registrations
            WHEN NEW.cube_id='failure' BEGIN SELECT RAISE(ABORT,'injected registration failure'); END")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .create_and_register_owned_memos_cube(&alice, "failure")
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_is_registered(&alice, "failure")
                .await
                .unwrap()
        );
        let memberships: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memos_user_cubes WHERE cube_id='failure'")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(memberships, 0);
        sqlx::query("CREATE TRIGGER reject_owned_alias BEFORE INSERT ON memos_cube_aliases WHEN NEW.alias='bad-alias' BEGIN SELECT RAISE(ABORT,'injected alias failure'); END")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .create_and_register_owned_memos_cube_as(
                    &alice,
                    "atomic-alias-failure",
                    Some("bad-alias")
                )
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_is_registered(&alice, "atomic-alias-failure")
                .await
                .unwrap()
        );
        store
            .create_and_register_owned_memos_cube_as(&alice, "aliased", Some("loaded"))
            .await
            .unwrap();
        assert_eq!(
            store.memos_cube_aliases(&alice).await.unwrap()[0].cube_id,
            "aliased"
        );
        assert!(
            store
                .registered_memos_cube_views(&alice)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .create_and_register_owned_memos_cube(&alice, "cube")
            .await
            .unwrap();
        store
            .create_and_register_owned_memos_cube(&alice, "cube")
            .await
            .unwrap();
        assert_eq!(
            store
                .registered_memos_cube_views(&alice)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .create_and_register_owned_memos_cube(&bob, "cube")
                .await
                .is_err()
        );
        assert!(!store.memos_cube_access(&bob, "cube").await.unwrap());
        store.grant_memos_cube(&alice, "cube", "bob").await.unwrap();
        assert!(
            store
                .create_and_register_owned_memos_cube(&bob, "cube")
                .await
                .is_err()
        );
        assert_eq!(
            store
                .memos_cube(&alice, "cube")
                .await
                .unwrap()
                .unwrap()
                .owner_id,
            "alice"
        );
        store
            .create_memos_user(
                &alice,
                "guest",
                "Guest",
                crate::memos_users::UserRole::Guest,
            )
            .await
            .unwrap();
        let guest =
            MemoryAccessContext::for_session("workspace", &session, Some("guest".into()), None);
        assert!(
            store
                .create_and_register_owned_memos_cube(&guest, "guest-cube")
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_is_registered(&alice, "guest-cube")
                .await
                .unwrap()
        );
        drop(store);
        let reopened = SqliteMemoryStore::new(path).await.unwrap();
        assert_eq!(
            reopened
                .registered_memos_cube_views(&alice)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct CubeRegistration {
    pub cube_id: String,
    pub source: String,
    pub registered_at: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct CubeAlias {
    pub alias: String,
    pub cube_id: String,
    pub registered_at: i64,
}

impl SqliteMemoryStore {
    /// A user-local loaded name never changes the canonical Cube identity or
    /// grants access. Conflicting aliases cannot silently switch their target.
    pub async fn register_memos_cube_alias(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        alias: &str,
    ) -> DatabaseResult<()> {
        let mut connection = self.pool.acquire().await.map_err(DatabaseError::Sqlite)?;
        register_alias_in(&mut connection, access, cube, alias).await
    }
}

pub(crate) async fn register_alias_in(
    connection: &mut sqlx::SqliteConnection,
    access: &MemoryAccessContext,
    cube: &str,
    alias: &str,
) -> DatabaseResult<()> {
    if alias.trim().is_empty() || alias.len() > 4096 || alias.chars().any(char::is_control) {
        return Err(DatabaseError::InvalidInput("invalid Cube alias".into()));
    }
    let changed = sqlx::query("INSERT INTO memos_cube_aliases(workspace,user_id,alias,cube_id,registered_at)
            SELECT c.workspace,u.user_id,?,c.cube_id,? FROM memos_cubes c
            JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1
            WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1
            AND NOT EXISTS(SELECT 1 FROM memos_cubes other WHERE other.workspace=c.workspace AND other.cube_id=?)
            AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(
                SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))
            ON CONFLICT(workspace,user_id,alias) DO UPDATE SET cube_id=excluded.cube_id
            WHERE memos_cube_aliases.cube_id=excluded.cube_id")
            .bind(alias).bind(chrono::Utc::now().timestamp()).bind(&access.user_id)
            .bind(&access.workspace_id).bind(cube).bind(alias)
            .execute(connection).await.map_err(DatabaseError::Sqlite)?.rows_affected();
    if changed == 0 {
        return Err(DatabaseError::InvalidInput(
            "Cube alias unavailable, conflicting, or unauthorized".into(),
        ));
    }
    Ok(())
}
impl SqliteMemoryStore {
    /// Authorization is evaluated on every lookup, including retained aliases
    /// after grants are revoked or users/Cubes are disabled.
    pub async fn memos_cube_aliases(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<CubeAlias>> {
        self.validate_cube_view_user(access).await?;
        sqlx::query_as("SELECT r.alias,r.cube_id,r.registered_at FROM memos_cube_aliases r
            JOIN memos_cubes c ON c.workspace=r.workspace AND c.cube_id=r.cube_id AND c.is_active=1
            JOIN memos_users u ON u.workspace=r.workspace AND u.user_id=r.user_id AND u.is_active=1
            WHERE r.workspace=? AND r.user_id=? AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(
                SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))
            ORDER BY r.registered_at,r.alias")
            .bind(&access.workspace_id).bind(&access.user_id).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn unregister_memos_cube_alias(
        &self,
        access: &MemoryAccessContext,
        alias: &str,
    ) -> DatabaseResult<bool> {
        self.validate_cube_view_user(access).await?;
        Ok(sqlx::query(
            "DELETE FROM memos_cube_aliases WHERE workspace=? AND user_id=? AND alias=?",
        )
        .bind(&access.workspace_id)
        .bind(&access.user_id)
        .bind(alias)
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?
        .rows_affected()
            > 0)
    }
    /// Atomically create an owned configured Cube and load its view. Existing
    /// foreign/inactive Cubes are never adopted or reactivated by registration.
    pub async fn create_and_register_owned_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<()> {
        self.create_and_register_owned_memos_cube_as(access, cube, None)
            .await
    }
    pub async fn create_and_register_owned_memos_cube_as(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        alias: Option<&str>,
    ) -> DatabaseResult<()> {
        if cube.trim().is_empty() || cube.chars().any(char::is_control) {
            return Err(DatabaseError::InvalidInput(
                "invalid Cube identifier".into(),
            ));
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Cube owner required".into()))?;
        let now = chrono::Utc::now().timestamp();
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        sqlx::query(
            "INSERT INTO memos_cubes(workspace,cube_id,cube_name,owner_id,created_at,updated_at)
            SELECT workspace,?,?,user_id,?,? FROM memos_users
            WHERE workspace=? AND user_id=? AND is_active=1 AND role!='GUEST'
            ON CONFLICT(workspace,cube_id) DO NOTHING",
        )
        .bind(cube)
        .bind(cube)
        .bind(now)
        .bind(now)
        .bind(&access.workspace_id)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        let valid: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u
            ON u.workspace=c.workspace AND u.user_id=c.owner_id
            WHERE c.workspace=? AND c.cube_id=? AND c.owner_id=? AND c.is_active=1
            AND u.is_active=1 AND u.role!='GUEST'",
        )
        .bind(&access.workspace_id)
        .bind(cube)
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if valid != 1 {
            return Err(DatabaseError::InvalidInput(
                "Cube unavailable to registering owner".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO memos_user_cubes(workspace,user_id,cube_id,created_at) VALUES(?,?,?,?)
            ON CONFLICT(workspace,user_id,cube_id) DO NOTHING",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .bind(cube)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if let Some(alias) = alias.filter(|alias| *alias != cube) {
            register_alias_in(&mut tx, access, cube, alias).await?;
        } else {
            sqlx::query("INSERT INTO memos_cube_registrations(workspace,user_id,cube_id,source,registered_at)
                VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO NOTHING")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(cube).bind(now)
                .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    async fn validate_cube_view_user(&self, access: &MemoryAccessContext) -> DatabaseResult<()> {
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("cube registration requires a user".into())
        })?;
        if !self.validate_memos_user(access, user).await? {
            return Err(DatabaseError::InvalidInput(
                "inactive cube registration user".into(),
            ));
        }
        Ok(())
    }
    /// Idempotently load an existing cube for the caller. The SQL checks current
    /// ACLs in the same statement that records registration; no user is granted
    /// access merely by knowing a cube name or filesystem path.
    pub async fn register_memos_cube_view(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        source: &str,
    ) -> DatabaseResult<()> {
        if source.trim().is_empty() || source.chars().any(char::is_control) {
            return Err(DatabaseError::InvalidInput(
                "invalid cube registration source".into(),
            ));
        }
        let changed = sqlx::query("INSERT INTO memos_cube_registrations(workspace,user_id,cube_id,source,registered_at)
            SELECT c.workspace,u.user_id,c.cube_id,?,? FROM memos_cubes c
            JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1
            WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1
            AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(
                SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))
            AND (?=c.cube_id OR ?=c.cube_name OR ?=c.cube_path)
            ON CONFLICT(workspace,user_id,cube_id) DO UPDATE SET source=excluded.source")
            .bind(source).bind(chrono::Utc::now().timestamp()).bind(&access.user_id)
            .bind(&access.workspace_id).bind(cube).bind(source).bind(source).bind(source)
            .execute(&self.pool).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        if changed == 0 {
            return Err(DatabaseError::InvalidInput(
                "cube unavailable or registration source mismatch".into(),
            ));
        }
        Ok(())
    }

    /// Re-evaluate ACLs when reading a view, so revoked and inactive cubes are
    /// never returned even when their registration predates the revocation.
    pub async fn registered_memos_cube_views(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<CubeRegistration>> {
        self.validate_cube_view_user(access).await?;
        sqlx::query_as("SELECT r.cube_id,r.source,r.registered_at FROM memos_cube_registrations r
            JOIN memos_cubes c ON c.workspace=r.workspace AND c.cube_id=r.cube_id AND c.is_active=1
            JOIN memos_users u ON u.workspace=r.workspace AND u.user_id=r.user_id AND u.is_active=1
            WHERE r.workspace=? AND r.user_id=? AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(
                SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))
            ORDER BY r.registered_at,r.cube_id")
            .bind(&access.workspace_id).bind(&access.user_id).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }

    /// Unloading a view leaves stored memories, cube ownership, and grants intact.
    pub async fn unregister_memos_cube_view(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<bool> {
        self.validate_cube_view_user(access).await?;
        Ok(sqlx::query(
            "DELETE FROM memos_cube_registrations WHERE workspace=? AND user_id=? AND cube_id=?",
        )
        .bind(&access.workspace_id)
        .bind(&access.user_id)
        .bind(cube)
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?
        .rows_affected()
            > 0)
    }
}
