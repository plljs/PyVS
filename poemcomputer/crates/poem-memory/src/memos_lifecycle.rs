use crate::memos_cube::TextCube;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const REGISTRY_VERSION: u32 = 1;
const MANIFEST_FILE: &str = "lifecycle.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CubeBackend {
    Local,
    Remote(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CubeRole {
    Owner,
    Writer,
    Reader,
}
impl CubeRole {
    fn can_write(self) -> bool {
        matches!(self, Self::Owner | Self::Writer)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CubeLifecycleSnapshot {
    pub version: u32,
    pub cube_id: String,
    pub owner_user_id: String,
    pub roles: BTreeMap<String, CubeRole>,
    pub backend: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    /// Whether the cube is active.  Python's UserManager uses a soft delete
    /// (`is_active=False`), so retain this state across restarts.
    #[serde(default = "default_active")]
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CubeDescriptor {
    pub cube_id: String,
    pub owner_user_id: String,
    pub role: CubeRole,
    pub backend: CubeBackend,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CubeLifecycleError {
    InvalidIdentifier,
    CubeNotFound,
    CubeAlreadyExists,
    AccessDenied,
    UnsupportedBackend(String),
    InvalidManifest(String),
    Storage(String),
}
impl std::fmt::Display for CubeLifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidIdentifier => write!(f, "cube and user identifiers must not be empty"),
            Self::CubeNotFound => write!(f, "cube not found"),
            Self::CubeAlreadyExists => write!(f, "cube already exists"),
            Self::AccessDenied => write!(f, "user is not authorized for cube operation"),
            Self::UnsupportedBackend(backend) => {
                write!(f, "remote cube backend unsupported: {}", backend)
            }
            Self::InvalidManifest(error) => write!(f, "invalid cube lifecycle manifest: {}", error),
            Self::Storage(error) => write!(f, "cube storage error: {}", error),
        }
    }
}
impl std::error::Error for CubeLifecycleError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LifecycleManifest {
    version: u32,
    cube_id: String,
    owner_user_id: String,
    roles: BTreeMap<String, CubeRole>,
    backend: String,
    created_at_ms: u64,
    updated_at_ms: u64,
    #[serde(default = "default_active")]
    is_active: bool,
}
impl LifecycleManifest {
    fn snapshot(&self) -> CubeLifecycleSnapshot {
        CubeLifecycleSnapshot {
            version: self.version,
            cube_id: self.cube_id.clone(),
            owner_user_id: self.owner_user_id.clone(),
            roles: self.roles.clone(),
            backend: self.backend.clone(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            is_active: self.is_active,
        }
    }
}

pub struct LocalCubeRegistry {
    root: PathBuf,
}
impl LocalCubeRegistry {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, CubeLifecycleError> {
        let registry = Self { root: root.into() };
        std::fs::create_dir_all(&registry.root).map_err(storage)?;
        Ok(registry)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn create(
        &self,
        user_id: &str,
        cube_id: &str,
    ) -> Result<CubeDescriptor, CubeLifecycleError> {
        self.create_with_backend(user_id, cube_id, CubeBackend::Local)
    }
    pub fn create_with_backend(
        &self,
        user_id: &str,
        cube_id: &str,
        backend: CubeBackend,
    ) -> Result<CubeDescriptor, CubeLifecycleError> {
        validate_identifier(user_id)?;
        validate_identifier(cube_id)?;
        ensure_local(&backend)?;
        let directory = self.cube_path(cube_id)?;
        if directory.exists() {
            return Err(CubeLifecycleError::CubeAlreadyExists);
        }
        let cube = TextCube::new(user_id, cube_id).map_err(CubeLifecycleError::Storage)?;
        cube.dump(&directory).map_err(CubeLifecycleError::Storage)?;
        let now = now_ms();
        let mut roles = BTreeMap::new();
        roles.insert(user_id.to_owned(), CubeRole::Owner);
        let manifest = LifecycleManifest {
            version: REGISTRY_VERSION,
            cube_id: cube_id.to_owned(),
            owner_user_id: user_id.to_owned(),
            roles,
            backend: "local".into(),
            created_at_ms: now,
            updated_at_ms: now,
            is_active: true,
        };
        if let Err(error) = self.write_manifest(&directory, &manifest) {
            let _ = std::fs::remove_dir_all(&directory);
            return Err(error);
        }
        Ok(descriptor(&manifest, CubeRole::Owner))
    }
    pub fn list(&self, user_id: &str) -> Result<Vec<CubeDescriptor>, CubeLifecycleError> {
        validate_identifier(user_id)?;
        let mut result = Vec::new();
        for entry in std::fs::read_dir(&self.root).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            if !entry.file_type().map_err(storage)?.is_dir() {
                continue;
            }
            let manifest = self.read_manifest(&entry.path())?;
            if manifest.is_active {
                if let Some(role) = manifest.roles.get(user_id).copied() {
                    result.push(descriptor(&manifest, role));
                }
            }
        }
        result.sort_by(|left, right| left.cube_id.cmp(&right.cube_id));
        Ok(result)
    }
    pub fn delete(&self, user_id: &str, cube_id: &str) -> Result<(), CubeLifecycleError> {
        let manifest = self.authorized_manifest(user_id, cube_id, CubeRole::Owner)?;
        if manifest.owner_user_id != user_id {
            return Err(CubeLifecycleError::AccessDenied);
        }
        // Python's user manager performs a soft delete. Keep the cube data
        // and membership for audit/recovery while making it inaccessible.
        let path = self.cube_path(cube_id)?;
        let mut manifest = self.read_manifest(&path)?;
        manifest.is_active = false;
        manifest.updated_at_ms = now_ms();
        self.write_manifest(&path, &manifest)
    }
    pub fn clone_cube(
        &self,
        user_id: &str,
        source_cube_id: &str,
        target_cube_id: &str,
    ) -> Result<CubeDescriptor, CubeLifecycleError> {
        self.authorized_manifest(user_id, source_cube_id, CubeRole::Reader)?;
        let source = TextCube::load(&self.cube_path(source_cube_id)?)
            .map_err(CubeLifecycleError::Storage)?;
        let target_descriptor = self.create(user_id, target_cube_id)?;
        let target_manifest = self.read_manifest(&self.cube_path(target_cube_id)?)?;
        let mut target = TextCube::load(&self.cube_path(target_cube_id)?)
            .map_err(CubeLifecycleError::Storage)?;
        target
            .memory
            .add(source.memory.get_all())
            .map_err(CubeLifecycleError::Storage)?;
        std::fs::remove_dir_all(self.cube_path(target_cube_id)?).map_err(storage)?;
        target
            .dump(&self.cube_path(target_cube_id)?)
            .map_err(CubeLifecycleError::Storage)?;
        self.write_manifest(&self.cube_path(target_cube_id)?, &target_manifest)?;
        Ok(target_descriptor)
    }
    pub fn set_role(
        &self,
        owner_user_id: &str,
        cube_id: &str,
        user_id: &str,
        role: CubeRole,
    ) -> Result<CubeLifecycleSnapshot, CubeLifecycleError> {
        validate_identifier(user_id)?;
        let mut manifest = self.authorized_manifest(owner_user_id, cube_id, CubeRole::Owner)?;
        if manifest.owner_user_id != owner_user_id
            || (user_id == owner_user_id && role != CubeRole::Owner)
        {
            return Err(CubeLifecycleError::AccessDenied);
        }
        manifest.roles.insert(user_id.to_owned(), role);
        manifest.updated_at_ms = now_ms();
        self.write_manifest(&self.cube_path(cube_id)?, &manifest)?;
        Ok(manifest.snapshot())
    }
    pub fn snapshot(
        &self,
        user_id: &str,
        cube_id: &str,
    ) -> Result<CubeLifecycleSnapshot, CubeLifecycleError> {
        Ok(self
            .authorized_manifest(user_id, cube_id, CubeRole::Reader)?
            .snapshot())
    }
    pub fn load(&self, user_id: &str, cube_id: &str) -> Result<TextCube, CubeLifecycleError> {
        self.authorized_manifest(user_id, cube_id, CubeRole::Reader)?;
        TextCube::load(&self.cube_path(cube_id)?).map_err(CubeLifecycleError::Storage)
    }
    pub fn save(&self, user_id: &str, cube: &TextCube) -> Result<(), CubeLifecycleError> {
        let cube_id = cube.config.cube_id.clone();
        self.authorized_manifest(user_id, &cube_id, CubeRole::Writer)?;
        let directory = self.cube_path(&cube_id)?;
        let parent = directory
            .parent()
            .ok_or_else(|| CubeLifecycleError::Storage("cube has no parent directory".into()))?;
        let staging = tempfile::tempdir_in(parent).map_err(storage)?;
        let staged_cube = staging.path().join("cube");
        cube.dump(&staged_cube)
            .map_err(CubeLifecycleError::Storage)?;
        let mut manifest = self.read_manifest(&directory)?;
        // Saving a cube is a lifecycle mutation.  Keep the persisted
        // timestamp in sync with role updates so callers can reliably use
        // `updated_at_ms` to detect a changed snapshot after reload.
        manifest.updated_at_ms = now_ms();
        std::fs::remove_dir_all(&directory).map_err(storage)?;
        std::fs::rename(&staged_cube, &directory).map_err(storage)?;
        self.write_manifest(&directory, &manifest)
    }
    fn authorized_manifest(
        &self,
        user_id: &str,
        cube_id: &str,
        required: CubeRole,
    ) -> Result<LifecycleManifest, CubeLifecycleError> {
        validate_identifier(user_id)?;
        let manifest = self.read_manifest(&self.cube_path(cube_id)?)?;
        if !manifest.is_active {
            return Err(CubeLifecycleError::CubeNotFound);
        }
        let role = manifest
            .roles
            .get(user_id)
            .copied()
            .ok_or(CubeLifecycleError::AccessDenied)?;
        if required == CubeRole::Writer && !role.can_write() {
            return Err(CubeLifecycleError::AccessDenied);
        }
        Ok(manifest)
    }
    fn cube_path(&self, cube_id: &str) -> Result<PathBuf, CubeLifecycleError> {
        validate_identifier(cube_id)?;
        Ok(self.root.join(cube_id))
    }
    fn read_manifest(&self, directory: &Path) -> Result<LifecycleManifest, CubeLifecycleError> {
        let bytes = std::fs::read(directory.join(MANIFEST_FILE)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CubeLifecycleError::CubeNotFound
            } else {
                storage(e)
            }
        })?;
        let manifest: LifecycleManifest = serde_json::from_slice(&bytes)
            .map_err(|e| CubeLifecycleError::InvalidManifest(e.to_string()))?;
        if manifest.version != REGISTRY_VERSION || manifest.backend != "local" {
            return Err(CubeLifecycleError::InvalidManifest(
                "unsupported lifecycle manifest".into(),
            ));
        }
        // Validate the persisted identity and role invariants before exposing
        // a cube.  A hand-edited or partially-written manifest must never be
        // allowed to make one directory appear as another cube, or grant
        // ownership to an invalid principal.
        validate_identifier(&manifest.cube_id)
            .map_err(|_| CubeLifecycleError::InvalidManifest("invalid cube identifier".into()))?;
        validate_identifier(&manifest.owner_user_id)
            .map_err(|_| CubeLifecycleError::InvalidManifest("invalid owner identifier".into()))?;
        let directory_cube_id = directory
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| CubeLifecycleError::InvalidManifest("invalid cube directory".into()))?;
        if directory_cube_id != manifest.cube_id {
            return Err(CubeLifecycleError::InvalidManifest(
                "manifest cube_id does not match directory".into(),
            ));
        }
        if manifest.roles.get(&manifest.owner_user_id) != Some(&CubeRole::Owner) {
            return Err(CubeLifecycleError::InvalidManifest(
                "manifest owner role is missing".into(),
            ));
        }
        // Missing is_active is accepted for manifests written by version 1;
        // serde default upgrades them to active on read.
        for (user_id, role) in &manifest.roles {
            validate_identifier(user_id).map_err(|_| {
                CubeLifecycleError::InvalidManifest("invalid role principal".into())
            })?;
            if *user_id == manifest.owner_user_id && *role != CubeRole::Owner {
                return Err(CubeLifecycleError::InvalidManifest(
                    "owner role cannot be downgraded".into(),
                ));
            }
        }
        Ok(manifest)
    }
    fn write_manifest(
        &self,
        directory: &Path,
        manifest: &LifecycleManifest,
    ) -> Result<(), CubeLifecycleError> {
        let bytes = serde_json::to_vec_pretty(manifest)
            .map_err(|e| CubeLifecycleError::InvalidManifest(e.to_string()))?;
        std::fs::write(directory.join(MANIFEST_FILE), bytes).map_err(storage)
    }
}
fn descriptor(manifest: &LifecycleManifest, role: CubeRole) -> CubeDescriptor {
    CubeDescriptor {
        cube_id: manifest.cube_id.clone(),
        owner_user_id: manifest.owner_user_id.clone(),
        role,
        backend: CubeBackend::Local,
        created_at_ms: manifest.created_at_ms,
        updated_at_ms: manifest.updated_at_ms,
        is_active: manifest.is_active,
    }
}
fn default_active() -> bool {
    true
}
fn ensure_local(backend: &CubeBackend) -> Result<(), CubeLifecycleError> {
    match backend {
        CubeBackend::Local => Ok(()),
        CubeBackend::Remote(endpoint) => {
            Err(CubeLifecycleError::UnsupportedBackend(endpoint.clone()))
        }
    }
}
fn validate_identifier(value: &str) -> Result<(), CubeLifecycleError> {
    if value.trim().is_empty()
        || value == "."
        || value == ".."
        || value.contains(['/', char::from(92)])
    {
        Err(CubeLifecycleError::InvalidIdentifier)
    } else {
        Ok(())
    }
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn storage(error: impl std::fmt::Display) -> CubeLifecycleError {
    CubeLifecycleError::Storage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos::TextualMemoryItem;

    #[test]
    fn local_registry_supports_lifecycle_roles_and_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let registry = LocalCubeRegistry::new(root.path()).unwrap();
        registry.create("alice", "one").unwrap();
        let mut cube = registry.load("alice", "one").unwrap();
        cube.memory
            .add(vec![TextualMemoryItem::new("local memory")])
            .unwrap();
        registry.save("alice", &cube).unwrap();
        let snapshot = registry
            .set_role("alice", "one", "bob", CubeRole::Reader)
            .unwrap();
        assert_eq!(snapshot.roles["alice"], CubeRole::Owner);
        assert_eq!(snapshot.roles["bob"], CubeRole::Reader);
        assert_eq!(registry.list("bob").unwrap()[0].role, CubeRole::Reader);
        assert!(matches!(
            registry.save("bob", &cube),
            Err(CubeLifecycleError::AccessDenied)
        ));
        assert_eq!(
            registry.load("bob", "one").unwrap().memory.get_all().len(),
            1
        );
        registry.clone_cube("bob", "one", "two").unwrap();
        assert_eq!(registry.list("bob").unwrap().len(), 2);
        assert!(matches!(
            registry.delete("bob", "one"),
            Err(CubeLifecycleError::AccessDenied)
        ));
        registry.delete("alice", "one").unwrap();
        assert!(registry.list("alice").unwrap().is_empty());
    }

    #[test]
    fn remote_backend_is_explicitly_unsupported_and_restart_keeps_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let registry = LocalCubeRegistry::new(root.path()).unwrap();
        let error = registry
            .create_with_backend(
                "alice",
                "remote",
                CubeBackend::Remote("https://example.test".into()),
            )
            .unwrap_err();
        assert!(matches!(error, CubeLifecycleError::UnsupportedBackend(_)));
        registry.create("alice", "one").unwrap();
        let before = registry.snapshot("alice", "one").unwrap();
        let reopened = LocalCubeRegistry::new(root.path()).unwrap();
        assert_eq!(reopened.snapshot("alice", "one").unwrap(), before);
    }

    #[test]
    fn saving_cube_advances_lifecycle_timestamp() {
        let root = tempfile::tempdir().unwrap();
        let registry = LocalCubeRegistry::new(root.path()).unwrap();
        registry.create("alice", "one").unwrap();
        let before = registry.snapshot("alice", "one").unwrap();
        // Ensure the wall clock has an opportunity to advance on coarse
        // Windows timers; the assertion also accepts an equal tick.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let cube = registry.load("alice", "one").unwrap();
        registry.save("alice", &cube).unwrap();
        let after = registry.snapshot("alice", "one").unwrap();
        assert!(after.updated_at_ms > before.updated_at_ms);
        assert_eq!(after.created_at_ms, before.created_at_ms);
    }

    #[test]
    fn tampered_manifest_identity_and_owner_role_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let registry = LocalCubeRegistry::new(root.path()).unwrap();
        registry.create("alice", "one").unwrap();
        let path = root.path().join("one").join(MANIFEST_FILE);
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["cube_id"] = serde_json::json!("other");
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(matches!(
            registry.snapshot("alice", "one"),
            Err(CubeLifecycleError::InvalidManifest(message)) if message.contains("does not match")
        ));

        manifest["cube_id"] = serde_json::json!("one");
        manifest["roles"]["alice"] = serde_json::json!("reader");
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(matches!(
            registry.snapshot("alice", "one"),
            Err(CubeLifecycleError::InvalidManifest(message)) if message.contains("owner role")
        ));
    }
}
