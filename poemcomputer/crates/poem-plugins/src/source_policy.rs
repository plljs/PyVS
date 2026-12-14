//! User-managed marketplace signing-key rotation and package/key revocation.
//! Publisher display names are not authenticated by a package-blob signature.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::Path,
};
const MAX_BYTES: u64 = 256 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Policy {
    pub version: u32,
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
    #[serde(default)]
    pub revoked_keys: BTreeSet<String>,
    #[serde(default)]
    pub revoked_packages: BTreeSet<String>,
    #[serde(default)]
    pub revoked_sources: BTreeSet<String>,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            version: 1,
            keys: BTreeMap::new(),
            revoked_keys: BTreeSet::new(),
            revoked_packages: BTreeSet::new(),
            revoked_sources: BTreeSet::new(),
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub revision: String,
    pub policy: Policy,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn default_path() -> std::path::PathBuf {
    poem_config::user_settings_file_path().with_file_name("plugin-source-policy.json")
}
/// Copy once into an owned staging file. Revocation checks the bytes extraction
/// will consume, rather than reopening a potentially changed user source path.
pub fn checked_archive_copy(source: &Path) -> Result<tempfile::NamedTempFile, String> {
    checked_archive_copy_at(source, &default_path())
}
fn checked_archive_copy_at(
    source: &Path,
    policy_path: &Path,
) -> Result<tempfile::NamedTempFile, String> {
    let mut input = std::fs::File::open(source).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let size = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if size == 0 {
            break;
        }
        total = total.saturating_add(size as u64);
        if total > crate::pvix::MAX_PVIX_BYTES {
            return Err("Plugin archive exceeds staging budget".into());
        }
        hasher.update(&buffer[..size]);
        staged
            .write_all(&buffer[..size])
            .map_err(|e| e.to_string())?;
    }
    staged.flush().map_err(|e| e.to_string())?;
    snapshot(policy_path)?
        .policy
        .check_package(&format!("{:x}", hasher.finalize()))?;
    Ok(staged)
}
fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn key_bytes(value: &str) -> Result<Vec<u8>, String> {
    if !hex(value, 64) {
        return Err("Ed25519 public key must be 64 lowercase hexadecimal characters".into());
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).map_err(|_| "Invalid public key".into()))
        .collect()
}
impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if self.keys.keys().any(|id| self.revoked_keys.contains(id)) {
            return Err("Revoked signing keys cannot be pinned again".into());
        }
        if self.version != 1
            || self.keys.len() > 32
            || self.revoked_keys.len() > 1024
            || self.revoked_packages.len() > 1024
            || self.revoked_sources.len() > 1024
        {
            return Err("Source policy version or capacity is invalid".into());
        }
        for (id, key) in &self.keys {
            if !hex(id, 64) || digest(&key_bytes(key)?) != *id {
                return Err("Key ID must equal SHA-256 of its Ed25519 public key bytes".into());
            }
        }
        if self
            .revoked_keys
            .iter()
            .chain(&self.revoked_packages)
            .chain(&self.revoked_sources)
            .any(|v| !hex(v, 64))
        {
            return Err("Revocations must be lowercase SHA-256 fingerprints".into());
        }
        Ok(())
    }
    pub fn check_package(&self, sha256: &str) -> Result<(), String> {
        if self.revoked_packages.contains(sha256) {
            Err("Plugin package has been explicitly revoked".into())
        } else {
            Ok(())
        }
    }
    pub fn check_source(&self, source_id: &str) -> Result<(), String> {
        if self.revoked_sources.contains(source_id) {
            Err("Plugin marketplace source has been explicitly revoked".into())
        } else {
            Ok(())
        }
    }
    pub fn signing_key(&self, key_id: Option<&str>, legacy: &[u8]) -> Result<Vec<u8>, String> {
        let key = if let Some(id) = key_id {
            key_bytes(self.keys.get(id).ok_or_else(||format!("Marketplace signing key {id} is not pinned in the source policy; add it explicitly (key id = SHA-256 of the 32-byte Ed25519 public key) before installing"))?)?
        } else {
            legacy.to_vec()
        };
        if key.len() != 32 {
            return Err("Ed25519 public key must contain 32 bytes".into());
        }
        if self.revoked_keys.contains(&digest(&key)) {
            return Err("Marketplace signing key has been explicitly revoked".into());
        }
        Ok(key)
    }
}
fn raw(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            return Err("Unsafe source policy file".into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        _ => {}
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Source policy exceeds 256 KiB".into());
    }
    Ok(Some(bytes))
}
fn token(path: &Path, bytes: Option<&[u8]>) -> Result<String, String> {
    let name = crate::identity::workspace_key(path)?;
    Ok(digest(
        &serde_json::to_vec(&(name, bytes.map(digest))).map_err(|e| e.to_string())?,
    ))
}
pub fn snapshot(path: &Path) -> Result<Snapshot, String> {
    let bytes = raw(path)?;
    let policy = match &bytes {
        Some(bytes) => serde_json::from_slice::<Policy>(bytes)
            .map_err(|_| "Source policy is damaged; preserve it for explicit repair")?,
        None => Policy::default(),
    };
    policy.validate()?;
    Ok(Snapshot {
        revision: token(path, bytes.as_deref())?,
        policy,
    })
}
pub fn management_snapshot(path: &Path) -> Result<serde_json::Value, String> {
    let bytes = raw(path)?;
    let revision = token(path, bytes.as_deref())?;
    match snapshot(path) {
        Ok(value) => serde_json::to_value(value).map_err(|e| e.to_string()),
        Err(_) => Ok(
            serde_json::json!({"revision":revision,"policy":null,"error":"Source policy is damaged or invalid. Replacing it requires explicit repair confirmation."}),
        ),
    }
}
pub fn save(path: &Path, expected_revision: &str, policy: &Policy) -> Result<Snapshot, String> {
    policy.validate()?;
    let bytes = serde_json::to_vec(policy).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Source policy exceeds 256 KiB".into());
    }
    let _lock = crate::persistence::exclusive_lock(&path.with_extension("lock"))?;
    let before = raw(path)?;
    if token(path, before.as_deref())? != expected_revision {
        return Err("Source policy changed; reload before saving".into());
    }
    poem_config::private_file::write_atomic(path, &bytes).map_err(|e| e.to_string())?;
    snapshot(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revoked_keys_cannot_be_saved_as_pinned() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("policy.json");
        let before = snapshot(&path).unwrap();
        let mut policy = Policy::default();
        let id = digest(&[1u8; 32]);
        policy.keys.insert(id.clone(), "01".repeat(32));
        policy.revoked_keys.insert(id.clone());
        assert!(policy.validate().unwrap_err().contains("cannot be pinned"));
        assert!(save(&path, &before.revision, &policy).is_err());
        assert!(!path.exists());
        policy.keys.remove(&id);
        assert!(save(&path, &before.revision, &policy).is_ok());
    }
    #[test]
    fn rotation_is_explicit_and_revocation_overrides_both_key_sources() {
        let key = vec![1u8; 32];
        let id = digest(&key);
        let mut p = Policy::default();
        p.keys.insert(id.clone(), "01".repeat(32));
        assert!(p.signing_key(Some(&id), &[]).is_ok());
        assert!(p.signing_key(Some(&"a".repeat(64)), &key).is_err());
        p.revoked_keys.insert(id.clone());
        assert!(p.signing_key(Some(&id), &key).is_err());
        assert!(p.signing_key(None, &key).is_err());
    }
    #[test]
    fn policy_changes_use_compare_and_set_and_missing_read_does_not_allocate() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("new/policy.json");
        let before = snapshot(&path).unwrap();
        assert!(!path.parent().unwrap().exists());
        let mut p = before.policy;
        p.revoked_packages.insert("a".repeat(64));
        save(&path, &before.revision, &p).unwrap();
        assert!(save(&path, &before.revision, &Policy::default()).is_err());
        assert!(
            snapshot(&path)
                .unwrap()
                .policy
                .check_package(&"a".repeat(64))
                .is_err()
        );
    }
    #[test]
    fn archive_revocation_checks_the_owned_copy_and_damage_blocks_verification() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("package");
        std::fs::write(&source, b"payload").unwrap();
        let policy = temp.path().join("policy.json");
        let staged = checked_archive_copy_at(&source, &policy).unwrap();
        std::fs::write(&source, b"replacement").unwrap();
        assert_eq!(std::fs::read(staged.path()).unwrap(), b"payload");
        let mut p = Policy::default();
        p.revoked_packages.insert(digest(b"replacement"));
        let view = snapshot(&policy).unwrap();
        save(&policy, &view.revision, &p).unwrap();
        assert!(checked_archive_copy_at(&source, &policy).is_err());
        std::fs::write(&policy, b"damaged").unwrap();
        assert!(checked_archive_copy_at(&source, &policy).is_err());
        assert!(management_snapshot(&policy).unwrap()["policy"].is_null());
    }
}
