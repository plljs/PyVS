//! Durable local textual Cube installations and optimistic snapshot updates.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct LocalCubeInstallation {
    pub config: Value,
    pub snapshot: Value,
    pub version: i64,
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn legacy_migration_plan_survives_reopen_and_fences_owner_source_and_target() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("legacy").unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        store.ensure_memos_identity(&alice).await.unwrap();
        store
            .create_memos_user(&alice, "bob", "Bob", crate::memos_users::UserRole::User)
            .await
            .unwrap();
        let mut config = json!({"model_schema":"memos.configs.mem_cube.GeneralMemCubeConfig","user_id":"alice","cube_id":"legacy",
            "text_mem":{"backend":"naive_text"},"act_mem":{"backend":"uninitialized"},"para_mem":{"backend":"uninitialized"},"pref_mem":{"backend":"uninitialized"}});
        let original = json!([{"id":uuid::Uuid::new_v4().to_string(),"memory":"legacy orchid","metadata":{"user_id":"alice","mem_cube_id":"legacy"}}]);
        store
            .install_local_memos_cube(&alice, &config, &original, "source")
            .await
            .unwrap();
        config["text_mem"]["backend"] = json!("general_text");
        sqlx::query("UPDATE memos_local_cubes SET config=? WHERE cube_id='legacy'")
            .bind(config.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .create_and_register_owned_memos_cube(&alice, "target")
            .await
            .unwrap();
        let source = store
            .local_memos_cube(&alice, "legacy")
            .await
            .unwrap()
            .unwrap();
        let proposal = |text| json!([{"id":uuid::Uuid::new_v4().to_string(),"memory":text,"metadata":{"user_id":"alice","mem_cube_id":"target"}}]);
        let planned = proposal("copied");
        let fingerprint = "a".repeat(64);
        assert_eq!(
            store
                .prepare_legacy_local_migration(
                    &alice,
                    "legacy",
                    "target",
                    &source,
                    &fingerprint,
                    &planned
                )
                .await
                .unwrap(),
            planned
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .prepare_legacy_local_migration(
                    &alice,
                    "legacy",
                    "target",
                    &source,
                    &fingerprint,
                    &proposal("different loser")
                )
                .await
                .unwrap(),
            planned
        );
        assert!(
            store
                .prepare_legacy_local_migration(
                    &alice,
                    "legacy",
                    "target",
                    &source,
                    &"b".repeat(64),
                    &planned
                )
                .await
                .is_err()
        );
        store
            .grant_memos_cube(&alice, "legacy", "bob")
            .await
            .unwrap();
        store
            .grant_memos_cube(&alice, "target", "bob")
            .await
            .unwrap();
        assert!(
            store
                .prepare_legacy_local_migration(
                    &bob,
                    "legacy",
                    "target",
                    &source,
                    &fingerprint,
                    &planned
                )
                .await
                .is_err()
        );
        sqlx::query("UPDATE memos_local_cubes SET version=version+1 WHERE cube_id='legacy'")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .prepare_legacy_local_migration(
                    &alice,
                    "legacy",
                    "target",
                    &source,
                    &fingerprint,
                    &planned
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .local_memos_cube(&alice, "legacy")
                .await
                .unwrap()
                .unwrap()
                .snapshot,
            original
        );
    }
    #[tokio::test]
    async fn installation_is_atomic_durable_and_owner_cas_prevents_lost_updates() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("local.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("install").unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        store.ensure_memos_identity(&alice).await.unwrap();
        store
            .create_memos_user(&alice, "bob", "Bob", crate::memos_users::UserRole::User)
            .await
            .unwrap();
        let config = |id: &str| {
            json!({"model_schema":"memos.configs.mem_cube.GeneralMemCubeConfig","user_id":"alice","cube_id":id,
            "text_mem":{"backend":"naive_text"},"act_mem":{"backend":"uninitialized"},"para_mem":{"backend":"uninitialized"},"pref_mem":{"backend":"uninitialized"}})
        };
        let snapshot = |id: &str, text: &str| json!([{"id":"11111111-1111-4111-8111-111111111111","memory":text,"metadata":{"user_id":"alice","mem_cube_id":id}}]);
        sqlx::query("CREATE TRIGGER reject_local_view BEFORE INSERT ON memos_cube_registrations WHEN NEW.cube_id='failure' BEGIN SELECT RAISE(ABORT,'injected'); END")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .install_local_memos_cube(
                    &alice,
                    &config("failure"),
                    &snapshot("failure", "initial"),
                    "source"
                )
                .await
                .is_err()
        );
        for table in [
            "memos_cubes",
            "memos_user_cubes",
            "memos_local_cubes",
            "memos_cube_registrations",
        ] {
            let count: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE cube_id='failure'"
            ))
            .fetch_one(&store.pool)
            .await
            .unwrap();
            assert_eq!(count, 0);
        }
        sqlx::query("CREATE TRIGGER reject_install_alias BEFORE INSERT ON memos_cube_aliases WHEN NEW.alias='reject' BEGIN SELECT RAISE(ABORT,'alias failure'); END")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .install_local_memos_cube_as(
                    &alice,
                    &config("alias-failure"),
                    &snapshot("alias-failure", "initial"),
                    "source",
                    Some("reject")
                )
                .await
                .is_err()
        );
        for table in [
            "memos_cubes",
            "memos_user_cubes",
            "memos_local_cubes",
            "memos_cube_registrations",
            "memos_cube_aliases",
        ] {
            let count: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE cube_id='alias-failure'"
            ))
            .fetch_one(&store.pool)
            .await
            .unwrap();
            assert_eq!(count, 0);
        }
        for _ in 0..2 {
            store
                .install_local_memos_cube_as(
                    &alice,
                    &config("named"),
                    &snapshot("named", "named memory"),
                    "source",
                    Some("named-view"),
                )
                .await
                .unwrap();
        }
        assert!(
            store
                .registered_memos_cube_views(&alice)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.memos_cube_aliases(&alice).await.unwrap()[0].cube_id,
            "named"
        );
        assert!(
            store
                .install_local_memos_cube_as(
                    &alice,
                    &config("alias-conflict"),
                    &snapshot("alias-conflict", "initial"),
                    "source",
                    Some("named-view")
                )
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_is_registered(&alice, "alias-conflict")
                .await
                .unwrap()
        );
        assert!(
            store
                .local_memos_cube(&alice, "alias-conflict")
                .await
                .unwrap()
                .is_none()
        );
        let config = config("cube");
        let mut vector_config = config.clone();
        vector_config["text_mem"]["backend"] = json!("general_text");
        assert!(
            store
                .install_local_memos_cube(&alice, &vector_config, &json!([]), "source")
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_is_registered(&alice, "cube")
                .await
                .unwrap()
        );
        let original = snapshot("cube", "initial");
        store
            .install_local_memos_cube(&alice, &config, &original, "source")
            .await
            .unwrap();
        store
            .install_local_memos_cube(&alice, &config, &original, "source")
            .await
            .unwrap();
        let initial = store
            .local_memos_cube(&alice, "cube")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial.version, 0);
        assert_eq!(
            store
                .registered_memos_cube_views(&alice)
                .await
                .unwrap()
                .len(),
            1
        );
        let mut adoption = config.clone();
        adoption["user_id"] = json!("bob");
        assert!(
            store
                .install_local_memos_cube(&bob, &adoption, &json!([]), "source")
                .await
                .is_err()
        );
        assert!(
            store
                .local_memos_cube(&bob, "cube")
                .await
                .unwrap()
                .is_none()
        );
        store.grant_memos_cube(&alice, "cube", "bob").await.unwrap();
        assert!(
            store
                .local_memos_cube(&bob, "cube")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .replace_local_memos_cube_snapshot(&bob, "cube", 0, &json!([]))
                .await
                .is_err()
        );
        let replacement = snapshot("cube", "changed");
        assert!(
            store
                .replace_local_memos_cube_snapshot(&alice, "cube", 0, &replacement)
                .await
                .unwrap()
        );
        assert!(
            !store
                .replace_local_memos_cube_snapshot(&alice, "cube", 0, &json!([]))
                .await
                .unwrap()
        );
        assert!(
            store
                .install_local_memos_cube(&alice, &config, &original, "source")
                .await
                .is_err()
        );
        let mut foreign = replacement.clone();
        foreign[0]["metadata"]["mem_cube_id"] = json!("other");
        assert!(
            store
                .replace_local_memos_cube_snapshot(&alice, "cube", 1, &foreign)
                .await
                .is_err()
        );
        sqlx::query("CREATE TRIGGER reject_local_update BEFORE UPDATE ON memos_local_cubes BEGIN SELECT RAISE(ABORT,'injected'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .replace_local_memos_cube_snapshot(&alice, "cube", 1, &json!([]))
                .await
                .is_err()
        );
        assert_eq!(
            store
                .local_memos_cube(&alice, "cube")
                .await
                .unwrap()
                .unwrap()
                .snapshot,
            replacement
        );
        store
            .revoke_memos_cube(&alice, "cube", "bob")
            .await
            .unwrap();
        assert!(
            store
                .local_memos_cube(&bob, "cube")
                .await
                .unwrap()
                .is_none()
        );
        drop(store);
        let reopened = SqliteMemoryStore::new(path).await.unwrap();
        let installed = reopened
            .local_memos_cube(&alice, "cube")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(installed.config, config);
        assert_eq!(installed.snapshot, replacement);
        assert_eq!(installed.version, 1);
    }
}
pub(crate) async fn initialize(pool: &sqlx::SqlitePool) -> DatabaseResult<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS memos_local_cubes (
        workspace TEXT NOT NULL,cube_id TEXT NOT NULL,config TEXT NOT NULL,snapshot TEXT NOT NULL,
        source TEXT NOT NULL,version INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(workspace,cube_id),
        FOREIGN KEY(workspace,cube_id) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE)")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    sqlx::query("CREATE TABLE IF NOT EXISTS memos_legacy_local_migrations (
        workspace TEXT NOT NULL,source_cube TEXT NOT NULL,target_cube TEXT NOT NULL,user_id TEXT NOT NULL,
        source_config TEXT NOT NULL,source_snapshot TEXT NOT NULL,source_version INTEGER NOT NULL,
        target_fingerprint TEXT NOT NULL,items TEXT NOT NULL,
        PRIMARY KEY(workspace,source_cube,target_cube),
        FOREIGN KEY(workspace,source_cube) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE,
        FOREIGN KEY(workspace,target_cube) REFERENCES memos_cubes(workspace,cube_id) ON DELETE CASCADE)")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}
fn invalid(reason: &str) -> DatabaseError {
    DatabaseError::InvalidInput(reason.into())
}
fn validate(config: &Value, snapshot: &Value, owner: &str, cube: &str) -> DatabaseResult<()> {
    if config["user_id"].as_str() != Some(owner)
        || config["cube_id"].as_str() != Some(cube)
        || config["model_schema"] != "memos.configs.mem_cube.GeneralMemCubeConfig"
        || config["text_mem"]["backend"] != "naive_text"
        || ["act_mem", "para_mem", "pref_mem"]
            .iter()
            .any(|slot| config[*slot]["backend"] != "uninitialized")
    {
        return Err(invalid("invalid local Cube configuration or ownership"));
    }
    let items = snapshot
        .as_array()
        .ok_or_else(|| invalid("local Cube snapshot must be an array"))?;
    if items.len() > 100000
        || config.to_string().len() > 1024 * 1024
        || snapshot.to_string().len() > 64 * 1024 * 1024
    {
        return Err(invalid("local Cube installation exceeds limit"));
    }
    let mut ids = std::collections::BTreeSet::new();
    for item in items {
        let id = item["id"]
            .as_str()
            .ok_or_else(|| invalid("local Cube memory ID missing"))?;
        let metadata = item["metadata"]
            .as_object()
            .ok_or_else(|| invalid("local Cube metadata must be an object"))?;
        if uuid::Uuid::parse_str(id).is_err()
            || !ids.insert(id)
            || !item["memory"].is_string()
            || [("user_id", owner), ("mem_cube_id", cube)]
                .iter()
                .any(|(key, expected)| {
                    metadata
                        .get(*key)
                        .is_some_and(|value| !value.is_null() && value.as_str() != Some(*expected))
                })
        {
            return Err(invalid("invalid local Cube memory or ownership"));
        }
    }
    Ok(())
}
impl SqliteMemoryStore {
    /// Reserve immutable IDs/content before migration can write to a remote
    /// store. Concurrent proposals and process restarts reuse the winning plan.
    pub async fn prepare_legacy_local_migration(
        &self,
        access: &MemoryAccessContext,
        source: &str,
        target: &str,
        expected: &LocalCubeInstallation,
        fingerprint: &str,
        items: &Value,
    ) -> DatabaseResult<Value> {
        let owner = access
            .user_id
            .as_deref()
            .ok_or_else(|| invalid("migration owner required"))?;
        if fingerprint.len() != 64 || !fingerprint.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid("invalid migration target fingerprint"));
        }
        validate(
            &serde_json::json!({"model_schema":"memos.configs.mem_cube.GeneralMemCubeConfig","user_id":owner,"cube_id":target,
            "text_mem":{"backend":"naive_text"},"act_mem":{"backend":"uninitialized"},"para_mem":{"backend":"uninitialized"},"pref_mem":{"backend":"uninitialized"}}),
            items,
            owner,
            target,
        )?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let row: Option<(String,String,i64)> = sqlx::query_as("SELECT l.config,l.snapshot,l.version FROM memos_local_cubes l
            JOIN memos_cubes s ON s.workspace=l.workspace AND s.cube_id=l.cube_id AND s.owner_id=? AND s.is_active=1
            JOIN memos_users u ON u.workspace=s.workspace AND u.user_id=s.owner_id AND u.is_active=1 AND u.role!='GUEST'
            JOIN memos_cubes t ON t.workspace=s.workspace AND t.cube_id=? AND t.owner_id=s.owner_id AND t.is_active=1
            WHERE l.workspace=? AND l.cube_id=?")
            .bind(owner).bind(target).bind(&access.workspace_id).bind(source).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let (config, snapshot, version) =
            row.ok_or_else(|| invalid("migration requires active owner of source and target"))?;
        let config_value: Value = serde_json::from_str(&config)
            .map_err(|_| invalid("corrupt migration source config"))?;
        let snapshot_value: Value = serde_json::from_str(&snapshot)
            .map_err(|_| invalid("corrupt migration source snapshot"))?;
        if config_value["text_mem"]["backend"] != "general_text"
            || config_value["cube_id"] != source
            || config_value["user_id"] != owner
            || version != expected.version
            || config_value != expected.config
            || snapshot_value != expected.snapshot
        {
            return Err(invalid(
                "legacy migration source changed or is not general_text",
            ));
        }
        sqlx::query("INSERT INTO memos_legacy_local_migrations(workspace,source_cube,target_cube,user_id,source_config,source_snapshot,source_version,target_fingerprint,items)
            VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(workspace,source_cube,target_cube) DO NOTHING")
            .bind(&access.workspace_id).bind(source).bind(target).bind(owner).bind(&config).bind(&snapshot).bind(version).bind(fingerprint).bind(items.to_string())
            .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let (saved_user,saved_config,saved_snapshot,saved_version,saved_fingerprint,saved_items): (String,String,String,i64,String,String) = sqlx::query_as(
            "SELECT user_id,source_config,source_snapshot,source_version,target_fingerprint,items FROM memos_legacy_local_migrations WHERE workspace=? AND source_cube=? AND target_cube=?")
            .bind(&access.workspace_id).bind(source).bind(target).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if saved_user != owner
            || saved_config != config
            || saved_snapshot != snapshot
            || saved_version != version
            || saved_fingerprint != fingerprint
        {
            return Err(invalid(
                "legacy migration plan conflicts with source or target configuration",
            ));
        }
        let plan =
            serde_json::from_str(&saved_items).map_err(|_| invalid("corrupt migration plan"))?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(plan)
    }
    /// Configuration, content, ownership, membership and loaded view publish
    /// together. Installation never overwrites an existing different Cube.
    pub async fn install_local_memos_cube(
        &self,
        access: &MemoryAccessContext,
        config: &Value,
        snapshot: &Value,
        source: &str,
    ) -> DatabaseResult<()> {
        self.install_local_memos_cube_as(access, config, snapshot, source, None)
            .await
    }
    /// Publish the installation and a caller-selected loaded name atomically.
    pub async fn install_local_memos_cube_as(
        &self,
        access: &MemoryAccessContext,
        config: &Value,
        snapshot: &Value,
        source: &str,
        alias: Option<&str>,
    ) -> DatabaseResult<()> {
        let owner = access
            .user_id
            .as_deref()
            .ok_or_else(|| invalid("local Cube owner required"))?;
        let cube = config["cube_id"]
            .as_str()
            .ok_or_else(|| invalid("local Cube ID required"))?;
        if cube.trim().is_empty()
            || cube.len() > 4096
            || cube.chars().any(char::is_control)
            || source.trim().is_empty()
            || source.len() > 32768
            || source.chars().any(char::is_control)
        {
            return Err(invalid("invalid local Cube identity or source"));
        }
        validate(config, snapshot, owner, cube)?;
        let now = chrono::Utc::now().timestamp();
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        sqlx::query("INSERT INTO memos_cubes(workspace,cube_id,cube_name,cube_path,owner_id,created_at,updated_at)
            SELECT workspace,?,?,?,user_id,?,? FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1 AND role!='GUEST'
            ON CONFLICT(workspace,cube_id) DO NOTHING")
            .bind(cube).bind(cube).bind(source).bind(now).bind(now).bind(&access.workspace_id).bind(owner)
            .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let allowed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=c.owner_id
            WHERE c.workspace=? AND c.cube_id=? AND c.owner_id=? AND c.is_active=1 AND u.is_active=1 AND u.role!='GUEST'")
            .bind(&access.workspace_id).bind(cube).bind(owner).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed != 1 {
            return Err(invalid("local Cube unavailable to installing owner"));
        }
        sqlx::query("INSERT INTO memos_local_cubes(workspace,cube_id,config,snapshot,source) VALUES(?,?,?,?,?) ON CONFLICT(workspace,cube_id) DO NOTHING")
            .bind(&access.workspace_id).bind(cube).bind(config.to_string()).bind(snapshot.to_string()).bind(source)
            .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let (stored_config, stored_snapshot): (String, String) = sqlx::query_as(
            "SELECT config,snapshot FROM memos_local_cubes WHERE workspace=? AND cube_id=?",
        )
        .bind(&access.workspace_id)
        .bind(cube)
        .fetch_one(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if serde_json::from_str::<Value>(&stored_config).ok().as_ref() != Some(config)
            || serde_json::from_str::<Value>(&stored_snapshot)
                .ok()
                .as_ref()
                != Some(snapshot)
        {
            return Err(invalid(
                "local Cube installation conflicts with existing content",
            ));
        }
        sqlx::query("INSERT INTO memos_user_cubes(workspace,user_id,cube_id,created_at) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO NOTHING")
            .bind(&access.workspace_id).bind(owner).bind(cube).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(alias) = alias.filter(|alias| *alias != cube) {
            crate::memos_cube_registration::register_alias_in(&mut tx, access, cube, alias).await?;
        } else {
            sqlx::query("INSERT INTO memos_cube_registrations(workspace,user_id,cube_id,source,registered_at) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO NOTHING")
                .bind(&access.workspace_id).bind(owner).bind(cube).bind(cube).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    /// A single scoped query rechecks active user/Cube/grant for retained clients.
    pub async fn local_memos_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<Option<LocalCubeInstallation>> {
        let row: Option<(String, String, i64)> = sqlx::query_as("SELECT l.config,l.snapshot,l.version FROM memos_local_cubes l
            JOIN memos_cubes c ON c.workspace=l.workspace AND c.cube_id=l.cube_id AND c.is_active=1
            JOIN memos_users u ON u.workspace=l.workspace AND u.user_id=? AND u.is_active=1
            WHERE l.workspace=? AND l.cube_id=? AND json_extract(l.config,'$.user_id')=c.owner_id AND json_extract(l.config,'$.cube_id')=c.cube_id
            AND (c.owner_id=u.user_id OR u.role IN ('ROOT','ADMIN') OR EXISTS(
            SELECT 1 FROM memos_user_cubes a WHERE a.workspace=l.workspace AND a.cube_id=l.cube_id AND a.user_id=u.user_id))")
            .bind(&access.user_id).bind(&access.workspace_id).bind(cube).fetch_optional(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        row.map(|(config, snapshot, version)| {
            Ok(LocalCubeInstallation {
                config: serde_json::from_str(&config)
                    .map_err(|_| invalid("corrupt local Cube configuration"))?,
                snapshot: serde_json::from_str(&snapshot)
                    .map_err(|_| invalid("corrupt local Cube snapshot"))?,
                version,
            })
        })
        .transpose()
    }
    /// Owner-only compare-and-swap prevents lost updates by independent workers.
    pub async fn replace_local_memos_cube_snapshot(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        expected_version: i64,
        snapshot: &Value,
    ) -> DatabaseResult<bool> {
        let owner = access
            .user_id
            .as_deref()
            .ok_or_else(|| invalid("local Cube owner required"))?;
        if expected_version < 0 || expected_version == i64::MAX {
            return Err(invalid("invalid local Cube version"));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let config: Option<String> = sqlx::query_scalar("SELECT l.config FROM memos_local_cubes l JOIN memos_cubes c ON c.workspace=l.workspace AND c.cube_id=l.cube_id
            JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=c.owner_id
            WHERE l.workspace=? AND l.cube_id=? AND c.owner_id=? AND c.is_active=1 AND u.is_active=1 AND u.role!='GUEST'")
            .bind(&access.workspace_id).bind(cube).bind(owner).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let config: Value = serde_json::from_str(
            &config.ok_or_else(|| invalid("local Cube unavailable to writing owner"))?,
        )
        .map_err(|_| invalid("corrupt local Cube configuration"))?;
        validate(&config, snapshot, owner, cube)?;
        let changed = sqlx::query("UPDATE memos_local_cubes SET snapshot=?,version=version+1 WHERE workspace=? AND cube_id=? AND version=?")
            .bind(snapshot.to_string()).bind(&access.workspace_id).bind(cube).bind(expected_version).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(changed == 1)
    }
}
