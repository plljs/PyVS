//! Durable native repair fence. Ordinary recovery never removes this file.
//! Callers creating a fence hold the common plugin-store lock. The fence is not
//! an authorization token and this module deliberately has no clear operation.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const FILE_NAME: &str = ".plugin-repair-fence.json";
const MAX_FENCE: u64 = 64 * 1024;
const MAX_JOURNALS: u64 = 32 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn identity(path: &Path) -> Result<String> {
    Ok(hash(
        poem_plugins::identity::workspace_key(path)?.as_bytes(),
    ))
}
fn checked(path: &Path) -> Result<PathBuf> {
    crate::plugin_legacy_repair::checked(path).map_err(str::to_owned)
}
fn journal_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    uuid::Uuid::parse_str(stem.strip_prefix("group-").unwrap_or(stem)).is_ok()
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let path = checked(path)?;
    if !fs::symlink_metadata(&path)
        .map_err(|_| "repair_evidence_unavailable")?
        .is_file()
    {
        return Err("repair_evidence_not_regular".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| "repair_evidence_unavailable")?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "repair_evidence_unreadable")?;
    if bytes.len() as u64 > limit {
        return Err("repair_evidence_budget_exceeded".into());
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Fence {
    pub version: u32,
    pub repair_id: String,
    pub store_id: String,
    pub workspace_id: String,
    pub review_token: String,
    pub evidence_manifest_sha256: String,
    pub journals: BTreeMap<String, String>,
}
impl Fence {
    pub(crate) fn prepare(
        root: &Path,
        workspace: &Path,
        review_token: String,
        evidence_manifest_sha256: String,
        journals: BTreeMap<String, String>,
    ) -> Result<Self> {
        let record = Self {
            version: 1,
            repair_id: uuid::Uuid::new_v4().to_string(),
            store_id: identity(&checked(root)?)?,
            workspace_id: identity(&checked(workspace)?)?,
            review_token,
            evidence_manifest_sha256,
            journals,
        };
        record.validate(root, workspace)?;
        Ok(record)
    }
    pub(crate) fn validate(&self, root: &Path, workspace: &Path) -> Result<()> {
        if self.version != 1
            || uuid::Uuid::parse_str(&self.repair_id).is_err()
            || self.store_id != identity(&checked(root)?)?
            || self.workspace_id != identity(&checked(workspace)?)?
            || !digest(&self.review_token)
            || !digest(&self.evidence_manifest_sha256)
            || self.journals.is_empty()
            || self.journals.len() > 64
            || self
                .journals
                .iter()
                .any(|(name, digest_value)| !journal_name(name) || !digest(digest_value))
        {
            return Err("invalid_repair_fence_binding".into());
        }
        Ok(())
    }
    pub(crate) fn evidence_directory(&self, root: &Path) -> PathBuf {
        root.join(".repair-evidence").join(&self.repair_id)
    }
}

/// Presence, malformed data and inaccessible metadata all close the gate.
pub(crate) fn pending(root: &Path) -> bool {
    let Ok(root) = checked(root) else { return true };
    match fs::symlink_metadata(root.join(FILE_NAME)) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
pub(crate) fn ensure_clear(root: &Path) -> Result<()> {
    if pending(root) {
        Err(
            "repair_in_progress: explicit repair review is required; recovery evidence preserved"
                .into(),
        )
    } else {
        Ok(())
    }
}
pub(crate) fn inspect(root: &Path, workspace: &Path) -> Result<Option<Fence>> {
    if !pending(root) {
        return Ok(None);
    }
    let record: Fence = serde_json::from_slice(&read(&root.join(FILE_NAME), MAX_FENCE)?)
        .map_err(|_| "invalid_repair_fence")?;
    record.validate(root, workspace)?;
    Ok(Some(record))
}

/// Evidence must already be private and durable. Until publication, original
/// journals remain in place. Atomic no-clobber linking never exposes half a fence.
pub(crate) fn create_with_held_lock(
    root: &Path,
    workspace: &Path,
    _held_lock: &File,
    record: &Fence,
) -> Result<()> {
    let root = checked(root)?;
    ensure_clear(&root)?;
    record.validate(&root, workspace)?;
    let manifest = read(
        &record.evidence_directory(&root).join("manifest.json"),
        MAX_FENCE,
    )?;
    if hash(&manifest) != record.evidence_manifest_sha256 {
        return Err("repair_evidence_manifest_changed".into());
    }
    let mut remaining = MAX_JOURNALS;
    for (name, expected) in &record.journals {
        let bytes = read(&root.join(".transactions").join(name), remaining)?;
        remaining -= bytes.len() as u64;
        if hash(&bytes) != *expected {
            return Err("repair_journal_changed".into());
        }
    }
    let bytes = serde_json::to_vec(record).map_err(|_| "repair_fence_serialization_failed")?;
    if bytes.len() as u64 > MAX_FENCE {
        return Err("repair_fence_budget_exceeded".into());
    }
    let stage = root.join(format!(".repair-fence-stage-{}", uuid::Uuid::new_v4()));
    let mut file =
        poem_config::private_file::create_new(&stage).map_err(|_| "repair_fence_stage_failed")?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "repair_fence_flush_failed")?;
    drop(file);
    // Both names have the same owner-only security descriptor. Unsupported
    // filesystems fail closed, leaving the original journals untouched.
    fs::hard_link(&stage, root.join(FILE_NAME)).map_err(|_| "repair_fence_publish_failed")?;
    let _ = fs::remove_file(stage);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_fence_is_bound_durable_and_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        fs::create_dir(root.join(".transactions")).unwrap();
        let lock = File::create(root.join(".plugin-store.lock")).unwrap();
        let name = format!("{}.json", uuid::Uuid::new_v4());
        fs::write(root.join(".transactions").join(&name), b"old evidence").unwrap();
        let record = Fence::prepare(
            &root,
            &root,
            "a".repeat(64),
            hash(b"private evidence manifest"),
            BTreeMap::from([(name.clone(), hash(b"old evidence"))]),
        )
        .unwrap();
        assert!(create_with_held_lock(&root, &root, &lock, &record).is_err());
        assert!(!pending(&root));
        fs::create_dir_all(record.evidence_directory(&root)).unwrap();
        poem_config::private_file::write_atomic(
            &record.evidence_directory(&root).join("manifest.json"),
            b"private evidence manifest",
        )
        .unwrap();
        create_with_held_lock(&root, &root, &lock, &record).unwrap();
        assert!(pending(&root));
        assert_eq!(inspect(&root, &root).unwrap(), Some(record.clone()));
        assert!(create_with_held_lock(&root, &root, &lock, &record).is_err());
        assert!(
            super::super::plugin_group_transaction::GroupStoreLock::acquire_recovery(&root)
                .is_err()
        );
        fs::remove_file(root.join(".transactions").join(&name)).unwrap();
        assert!(
            crate::plugin::plugin_store_recovery_pending(&root),
            "fence survives loss of original transaction names"
        );
        let workspace = tempfile::tempdir().unwrap();
        assert!(inspect(&root, workspace.path()).is_err());
        fs::write(root.join(FILE_NAME), b"broken").unwrap();
        assert!(pending(&root));
        assert!(inspect(&root, &root).is_err());
        assert!(crate::plugin::plugin_store_recovery_pending(&root));
    }
}
