//! Local MemOS administrator and API-key lifecycle facade.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

const STATE_FILE_NAME: &str = "memos-admin.json";
const STATE_VERSION: u8 = 1;

#[derive(Debug, thiserror::Error)]
pub enum MemOsAdminError {
    #[error("failed to read MemOS admin state: {0}")]
    Read(#[source] io::Error),
    #[error("failed to write MemOS admin state: {0}")]
    Write(#[source] io::Error),
    #[error("invalid MemOS admin state: {0}")]
    InvalidState(#[source] serde_json::Error),
    #[error("MemOS admin state is locked")]
    Lock,
    #[error("API key name must not be empty")]
    EmptyName,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemOsApiKey {
    pub id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub is_admin: bool,
}
impl MemOsApiKey {
    pub fn is_expired_at(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }
    pub fn is_active_at(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && !self.is_expired_at(now)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedMemOsApiKey {
    pub key: MemOsApiKey,
    pub secret: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemOsAdmin {
    pub id: String,
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemOsAdminBootstrap {
    pub admin: MemOsAdmin,
    pub api_key: CreatedMemOsApiKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    version: u8,
    admin: MemOsAdmin,
    keys: BTreeMap<String, StoredApiKey>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredApiKey {
    key: MemOsApiKey,
    secret_digest: String,
}

#[derive(Clone)]
pub struct MemOsAdminApi {
    state_path: PathBuf,
    state: Arc<Mutex<PersistedState>>,
}
pub type MemosAdminApi = MemOsAdminApi;

impl MemOsAdminApi {
    pub fn open(workspace: impl AsRef<Path>) -> Result<Self, MemOsAdminError> {
        Self::open_state_file(workspace.as_ref().join(".poemai").join(STATE_FILE_NAME))
    }
    pub fn open_state_file(path: impl AsRef<Path>) -> Result<Self, MemOsAdminError> {
        let state_path = path.as_ref().to_path_buf();
        let state = if state_path.is_file() {
            serde_json::from_slice(&fs::read(&state_path).map_err(MemOsAdminError::Read)?)
                .map_err(MemOsAdminError::InvalidState)?
        } else {
            Self::empty_state()
        };
        if state.version != STATE_VERSION {
            return Err(MemOsAdminError::Write(io::Error::other(format!(
                "unsupported state version {}",
                state.version
            ))));
        }
        Ok(Self {
            state_path,
            state: Arc::new(Mutex::new(state)),
        })
    }
    pub fn state_path(&self) -> &Path {
        &self.state_path
    }
    pub fn bootstrap_admin(&self) -> Result<MemOsAdminBootstrap, MemOsAdminError> {
        let mut state = self.lock_state()?;
        if let Some(stored) = state.keys.values().find(|item| item.key.is_admin).cloned() {
            return Ok(MemOsAdminBootstrap {
                admin: state.admin.clone(),
                api_key: CreatedMemOsApiKey {
                    key: stored.key,
                    secret: String::new(),
                },
            });
        }
        let created = create_stored_key("bootstrap-admin", None, true, Utc::now());
        let response = MemOsAdminBootstrap {
            admin: state.admin.clone(),
            api_key: CreatedMemOsApiKey {
                key: created.key.clone(),
                secret: created.secret,
            },
        };
        let mut next = state.clone();
        next.keys.insert(created.key.id.clone(), created.stored);
        self.persist(&next)?;
        *state = next;
        Ok(response)
    }
    pub fn create_api_key(
        &self,
        name: impl Into<String>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<CreatedMemOsApiKey, MemOsAdminError> {
        self.create_api_key_at(name, expires_at, Utc::now())
    }
    pub fn create_api_key_for(
        &self,
        name: impl Into<String>,
        expires_in: Option<Duration>,
    ) -> Result<CreatedMemOsApiKey, MemOsAdminError> {
        self.create_api_key(name, expires_in.map(|duration| Utc::now() + duration))
    }
    fn create_api_key_at(
        &self,
        name: impl Into<String>,
        expires_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CreatedMemOsApiKey, MemOsAdminError> {
        let name = name.into().trim().to_owned();
        if name.is_empty() {
            return Err(MemOsAdminError::EmptyName);
        }
        let created = create_stored_key(&name, expires_at, false, now);
        let response = CreatedMemOsApiKey {
            key: created.key.clone(),
            secret: created.secret,
        };
        let mut state = self.lock_state()?;
        let mut next = state.clone();
        next.keys.insert(created.key.id.clone(), created.stored);
        self.persist(&next)?;
        *state = next;
        Ok(response)
    }
    pub fn list_api_keys(&self) -> Result<Vec<MemOsApiKey>, MemOsAdminError> {
        let state = self.lock_state()?;
        Ok(state.keys.values().map(|item| item.key.clone()).collect())
    }
    pub fn revoke_api_key(&self, id: &str) -> Result<bool, MemOsAdminError> {
        let mut state = self.lock_state()?;
        let mut next = state.clone();
        let Some(stored) = next.keys.get_mut(id) else {
            return Ok(false);
        };
        if stored.key.revoked_at.is_none() {
            stored.key.revoked_at = Some(Utc::now());
            self.persist(&next)?;
            *state = next;
        }
        Ok(true)
    }
    pub fn validate_api_key(&self, secret: &str) -> Result<Option<MemOsApiKey>, MemOsAdminError> {
        let state = self.lock_state()?;
        let digest = digest_secret(secret);
        let now = Utc::now();
        Ok(state
            .keys
            .values()
            .find(|item| item.secret_digest == digest && item.key.is_active_at(now))
            .map(|item| item.key.clone()))
    }
    pub fn is_valid_api_key(&self, secret: &str) -> Result<bool, MemOsAdminError> {
        Ok(self.validate_api_key(secret)?.is_some())
    }
    fn empty_state() -> PersistedState {
        PersistedState {
            version: STATE_VERSION,
            admin: MemOsAdmin {
                id: Uuid::new_v4().to_string(),
                created_at: Utc::now(),
            },
            keys: BTreeMap::new(),
        }
    }
    fn lock_state(&self) -> Result<MutexGuard<'_, PersistedState>, MemOsAdminError> {
        self.state.lock().map_err(|_| MemOsAdminError::Lock)
    }
    fn persist(&self, state: &PersistedState) -> Result<(), MemOsAdminError> {
        let parent = self
            .state_path
            .parent()
            .ok_or_else(|| MemOsAdminError::Write(io::Error::other("state path has no parent")))?;
        fs::create_dir_all(parent).map_err(MemOsAdminError::Write)?;
        let temporary = self.state_path.with_extension("json.tmp");
        fs::write(
            &temporary,
            serde_json::to_vec_pretty(state).map_err(MemOsAdminError::InvalidState)?,
        )
        .map_err(MemOsAdminError::Write)?;
        fs::rename(&temporary, &self.state_path).map_err(MemOsAdminError::Write)
    }
}
struct CreatedStoredKey {
    key: MemOsApiKey,
    secret: String,
    stored: StoredApiKey,
}
fn create_stored_key(
    name: &str,
    expires_at: Option<DateTime<Utc>>,
    is_admin: bool,
    now: DateTime<Utc>,
) -> CreatedStoredKey {
    let secret = format!("memos_{}_{}", Uuid::new_v4(), Uuid::new_v4());
    let key = MemOsApiKey {
        id: Uuid::new_v4().to_string(),
        name: name.to_owned(),
        created_at: now,
        expires_at,
        revoked_at: None,
        is_admin,
    };
    let stored = StoredApiKey {
        key: key.clone(),
        secret_digest: digest_secret(&secret),
    };
    CreatedStoredKey {
        key,
        secret,
        stored,
    }
}
fn digest_secret(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn failed_persistence_does_not_publish_an_in_memory_key() {
        let directory = tempdir().unwrap();
        let blocked = directory.path().join("blocked");
        fs::write(&blocked, b"not a directory").unwrap();
        let api = MemOsAdminApi::open_state_file(blocked.join("admin.json")).unwrap();
        assert!(api.create_api_key("must not exist", None).is_err());
        assert!(api.list_api_keys().unwrap().is_empty());
        assert!(api.bootstrap_admin().is_err());
        assert!(api.list_api_keys().unwrap().is_empty());
    }
    #[test]
    fn bootstrap_is_idempotent_and_does_not_return_secret_twice() {
        let directory = tempdir().unwrap();
        let api = MemOsAdminApi::open(directory.path()).unwrap();
        let first = api.bootstrap_admin().unwrap();
        assert!(!first.api_key.secret.is_empty());
        assert!(api.is_valid_api_key(&first.api_key.secret).unwrap());
        let second = api.bootstrap_admin().unwrap();
        assert_eq!(first.admin, second.admin);
        assert_eq!(first.api_key.key, second.api_key.key);
        assert!(second.api_key.secret.is_empty());
    }
    #[test]
    fn keys_survive_reload_and_revoke() {
        let directory = tempdir().unwrap();
        let api = MemOsAdminApi::open(directory.path()).unwrap();
        let created = api.create_api_key("integration", None).unwrap();
        assert!(api.validate_api_key(&created.secret).unwrap().is_some());
        drop(api);
        let reloaded = MemOsAdminApi::open(directory.path()).unwrap();
        assert!(
            reloaded
                .validate_api_key(&created.secret)
                .unwrap()
                .is_some()
        );
        assert!(reloaded.revoke_api_key(&created.key.id).unwrap());
        assert!(
            reloaded
                .validate_api_key(&created.secret)
                .unwrap()
                .is_none()
        );
        assert!(!reloaded.revoke_api_key("missing").unwrap());
    }
    #[test]
    fn expired_keys_are_rejected() {
        let directory = tempdir().unwrap();
        let api = MemOsAdminApi::open(directory.path()).unwrap();
        let created = api
            .create_api_key("expired", Some(Utc::now() - Duration::seconds(1)))
            .unwrap();
        assert!(api.validate_api_key(&created.secret).unwrap().is_none());
        assert!(created.key.is_expired_at(Utc::now()));
    }
}
