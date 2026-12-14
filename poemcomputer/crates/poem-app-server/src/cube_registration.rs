//! Existing cube registration. New cubes continue to use the create operation.
use crate::memory_api::{MemoryApi, MemoryApiError, MemoryIdentity};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct RegisterCubeResponse {
    pub cube_id: String,
    pub cube_name_or_path: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_api::CreateCubeRequest;
    use poem_db::memos_users::UserRole;

    #[tokio::test]
    async fn existing_registration_persists_and_rechecks_acl_without_creating_unknown_cubes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let root = MemoryIdentity {
            workspace_id: "one".into(),
            cube_id: "cube".into(),
            user_id: Some("root".into()),
            agent_id: None,
            session_id: None,
        };
        api.create_cube(CreateCubeRequest {
            identity: root.clone(),
            name: Some("Notes".into()),
            path: Some("/stored/snapshot".into()),
        })
        .await
        .unwrap();
        let store = api.sqlite_store();
        store
            .create_memos_user(&root.access(), "alice", "Alice", UserRole::User)
            .await
            .unwrap();
        let mut alice = root.clone();
        alice.user_id = Some("alice".into());
        assert!(api.register_existing_cube(&alice, "Notes").await.is_err());
        store
            .grant_memos_cube(&root.access(), "cube", "alice")
            .await
            .unwrap();
        assert_eq!(
            api.register_existing_cube(&alice, "Notes")
                .await
                .unwrap()
                .cube_id,
            "cube"
        );
        api.register_existing_cube(&alice, "/stored/snapshot")
            .await
            .unwrap();
        let registrations = store
            .registered_memos_cube_views(&alice.access())
            .await
            .unwrap();
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].source, "/stored/snapshot");
        assert!(
            api.register_existing_cube(&alice, "/unknown/path")
                .await
                .is_err()
        );
        let mut unknown = root.clone();
        unknown.cube_id = "missing".into();
        assert!(
            api.register_existing_cube(&unknown, "missing")
                .await
                .is_err()
        );
        assert!(
            !store
                .memos_cube_access(&root.access(), "missing")
                .await
                .unwrap()
        );
        let mut foreign = alice.clone();
        foreign.workspace_id = "two".into();
        assert!(api.register_existing_cube(&foreign, "Notes").await.is_err());
        drop(api);
        drop(store);
        let reopened = MemoryApi::open(&path).await.unwrap();
        let store = reopened.sqlite_store();
        assert_eq!(
            store
                .registered_memos_cube_views(&alice.access())
                .await
                .unwrap()
                .len(),
            1
        );
        store
            .revoke_memos_cube(&root.access(), "cube", "alice")
            .await
            .unwrap();
        assert!(
            store
                .registered_memos_cube_views(&alice.access())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            reopened
                .register_existing_cube(&alice, "Notes")
                .await
                .is_err()
        );
        assert!(
            store
                .unregister_memos_cube_view(&alice.access(), "cube")
                .await
                .unwrap()
        );
        assert!(
            !store
                .unregister_memos_cube_view(&alice.access(), "cube")
                .await
                .unwrap()
        );
        assert!(
            store
                .memos_cube_access(&root.access(), "cube")
                .await
                .unwrap()
        );
    }
}

impl MemoryApi {
    /// Register an already stored, authorized cube by its ID, name or persisted
    /// path. Paths identify registry records and are never opened from a request.
    /// Loading an arbitrary disk/remote snapshot requires a bound cube runtime.
    pub async fn register_existing_cube(
        &self,
        identity: &MemoryIdentity,
        source: &str,
    ) -> Result<RegisterCubeResponse, MemoryApiError> {
        identity.validate()?;
        self.sqlite_store()
            .register_memos_cube_view(&identity.access(), &identity.cube_id, source)
            .await?;
        Ok(RegisterCubeResponse {
            cube_id: identity.cube_id.clone(),
            cube_name_or_path: source.into(),
        })
    }
}
