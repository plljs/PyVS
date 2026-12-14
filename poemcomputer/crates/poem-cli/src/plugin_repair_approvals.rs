//! Immutable approval chain storage. This is deliberately not an authorization
//! entry point: callers must still validate live state and explicit confirmation.
use super::{Fence, MAX_ARCHIVES, Result, archive_usage, checked, encode, hash, read, write_new};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
};

const MAX_GENERATIONS: usize = 32;
const MAX_ENTRIES: usize = 64;
const MAX_APPROVAL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CHAIN_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Approval {
    version: u32,
    pub(super) generation: u32,
    repair_id: String,
    fence_sha256: String,
    parent_sha256: String,
    /// Digest of the complete newly reviewed preview, not the old fence token.
    preview_sha256: String,
    /// Digest of separately staged exact settings evidence, including writers.
    settings_sha256: Option<String>,
    /// Evidence is in the same atomically published file as its approval. No
    /// mutable side file can be swapped after approval publication.
    pub(super) preview: serde_json::Value,
    pub(super) settings: Option<serde_json::Value>,
}

pub(super) fn management_token(
    fence: &Fence,
    generation: u32,
    parent: &str,
    preview: &serde_json::Value,
) -> Result<String> {
    Ok(hash(&encode(&(
        "poem.plugin.repair.reapproval.v2",
        &fence.repair_id,
        hash(&encode(fence)?),
        generation,
        parent,
        super::encoded_hash_bounded(preview, MAX_APPROVAL_BYTES as usize)?,
    ))?))
}
impl Approval {
    pub(super) fn management_token(&self, fence: &Fence) -> Result<String> {
        management_token(fence, self.generation, &self.parent_sha256, &self.preview)
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(super) fn head(directory: &Path, fence: &Fence) -> Result<(u32, String)> {
    let chain = verify_chain(directory, fence)?;
    Ok((chain.count as u32, chain.head_sha256))
}

/// Verification retains only the latest decoded record, not 32 full snapshots.
pub(super) struct VerifiedChain {
    count: usize,
    latest: Option<Approval>,
    head_sha256: String,
}
impl VerifiedChain {
    pub(super) fn len(&self) -> usize {
        self.count
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub(super) fn last(&self) -> Option<&Approval> {
        self.latest.as_ref()
    }
}

/// Generation zero is the original fence. A missing chain is valid v1 state.
/// Unknown files, gaps, alternate spellings and bad hashes fail closed. Staging
/// leftovers are not approval, but are bounded and counted against disk quota.
pub(super) fn verify_chain(directory: &Path, fence: &Fence) -> Result<VerifiedChain> {
    let fence_hash = hash(&encode(fence)?);
    let mut chain = VerifiedChain {
        count: 0,
        latest: None,
        head_sha256: fence_hash.clone(),
    };
    let directory = checked(&directory.join("approvals"))?;
    match fs::symlink_metadata(&directory) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(chain),
        Err(_) => return Err("repair_approval_unavailable".into()),
        Ok(m) if !m.is_dir() => return Err("repair_approval_not_directory".into()),
        Ok(_) => {}
    }
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for (count, item) in fs::read_dir(&directory)
        .map_err(|_| "repair_approval_unavailable")?
        .enumerate()
    {
        if count >= MAX_ENTRIES {
            return Err("repair_approval_entry_budget_exceeded".into());
        }
        let path = checked(&item.map_err(|_| "repair_approval_unavailable")?.path())?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("repair_approval_name_invalid")?;
        if let Some(id) = name.strip_prefix("stage-") {
            if uuid::Uuid::parse_str(id).is_err() {
                return Err("repair_approval_name_invalid".into());
            }
            let bytes = read(&path, MAX_APPROVAL_BYTES)?;
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or("repair_approval_budget_exceeded")?;
            if total > MAX_CHAIN_BYTES {
                return Err("repair_approval_budget_exceeded".into());
            }
            continue;
        }
        let generation = name
            .strip_prefix("approved-")
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or("repair_approval_name_invalid")?;
        if name != format!("approved-{generation:04}.json")
            || generation == 0
            || generation as usize > MAX_GENERATIONS
        {
            return Err("repair_approval_generation_invalid".into());
        }
        if files.insert(generation, path).is_some() {
            return Err("repair_approval_branch".into());
        }
    }
    for (generation, path) in files {
        let bytes = read(&path, MAX_APPROVAL_BYTES)?;
        total = total
            .checked_add(bytes.len() as u64)
            .ok_or("repair_approval_budget_exceeded")?;
        if total > MAX_CHAIN_BYTES {
            return Err("repair_approval_budget_exceeded".into());
        }
        let record: Approval =
            serde_json::from_slice(&bytes).map_err(|_| "repair_approval_invalid")?;
        if generation != chain.len() as u32 + 1
            || record.version != 2
            || record.generation != generation
            || record.repair_id != fence.repair_id
            || record.fence_sha256 != fence_hash
            || record.parent_sha256 != chain.head_sha256
            || !digest(&record.preview_sha256)
            || record.settings_sha256.as_ref().is_some_and(|s| !digest(s))
            || super::encoded_hash_bounded(&record.preview, MAX_APPROVAL_BYTES as usize)?
                != record.preview_sha256
            || record
                .settings
                .as_ref()
                .map(|s| super::encoded_hash_bounded(s, MAX_APPROVAL_BYTES as usize))
                .transpose()?
                != record.settings_sha256
        {
            return Err("repair_approval_binding_invalid".into());
        }
        chain.head_sha256 = hash(&bytes);
        chain.count += 1;
        chain.latest = Some(record);
    }
    Ok(chain)
}

/// Internal storage operation behind native management authorization and
/// CompletionV2. Caller holds the store lock and
/// supplies the exact chain head observed during explicit review. Publication
/// never replaces a generation or modifies the original fence/evidence.
pub(super) fn publish_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    expected_parent: &str,
    preview: serde_json::Value,
    settings: Option<serde_json::Value>,
    _held_lock: &File,
) -> Result<String> {
    if crate::plugin_repair_fence::inspect(root, workspace)?.as_ref() != Some(fence) {
        return Err("repair_fence_changed".into());
    }
    let archive = checked(&fence.evidence_directory(root))?;
    super::verify(root, workspace, settings_path, fence)?;
    let chain = verify_chain(&archive, fence)?;
    if chain.len() >= MAX_GENERATIONS {
        return Err("repair_approval_generation_limit".into());
    }
    let directory = archive.join("approvals");
    let parent = chain.head_sha256.clone();
    if parent != expected_parent {
        return Err("repair_approval_review_changed".into());
    }
    let record = Approval {
        version: 2,
        generation: chain.len() as u32 + 1,
        repair_id: fence.repair_id.clone(),
        fence_sha256: hash(&encode(fence)?),
        parent_sha256: parent,
        preview_sha256: super::encoded_hash_bounded(&preview, MAX_APPROVAL_BYTES as usize)?,
        settings_sha256: settings
            .as_ref()
            .map(|s| super::encoded_hash_bounded(s, MAX_APPROVAL_BYTES as usize))
            .transpose()?,
        preview,
        settings,
    };
    let bytes = super::encode_bounded(&record, MAX_APPROVAL_BYTES as usize)?;
    if bytes.len() as u64 > MAX_APPROVAL_BYTES
        || archive_usage(&root.join(".repair-evidence"))?
            .checked_add(2 * bytes.len() as u64)
            .is_none_or(|n| n > MAX_ARCHIVES)
    {
        return Err("repair_approval_budget_exceeded".into());
    }
    if !directory.exists() {
        fs::create_dir(&directory).map_err(|_| "repair_approval_create_failed")?;
    }
    checked(&directory)?;
    // Reserve one directory entry for the stage and one for the published name.
    if fs::read_dir(&directory)
        .map_err(|_| "repair_approval_unavailable")?
        .take(MAX_ENTRIES)
        .count()
        > MAX_ENTRIES - 2
    {
        return Err("repair_approval_entry_budget_exceeded".into());
    }
    let retained = fs::read_dir(&directory)
        .map_err(|_| "repair_approval_unavailable")?
        .try_fold(0u64, |total, item| {
            let path = checked(&item.map_err(|_| "repair_approval_unavailable")?.path())?;
            let length = fs::metadata(path)
                .map_err(|_| "repair_approval_unavailable")?
                .len();
            total
                .checked_add(length)
                .ok_or_else(|| "repair_approval_budget_exceeded".to_owned())
        })?;
    // Count both hard-link names conservatively, matching the verifier even
    // if cleanup is interrupted immediately after publication.
    if retained
        .checked_add(2 * bytes.len() as u64)
        .is_none_or(|n| n > MAX_CHAIN_BYTES)
    {
        return Err("repair_approval_budget_exceeded".into());
    }
    let stage = directory.join(format!("stage-{}", uuid::Uuid::new_v4()));
    write_new(&stage, &bytes)?;
    if crate::plugin_repair_fence::inspect(root, workspace)?.as_ref() != Some(fence) {
        return Err("repair_fence_changed".into());
    }
    let destination = directory.join(format!("approved-{:04}.json", record.generation));
    fs::hard_link(&stage, &destination).map_err(|_| "repair_approval_publish_failed")?;
    // Publication has succeeded even if removing the private stage fails.
    let _ = fs::remove_file(stage);
    verify_chain(&archive, fence)?;
    Ok(hash(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn fixture() -> (tempfile::TempDir, Fence) {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let fence = Fence::prepare(
            &root,
            &root,
            "a".repeat(64),
            "b".repeat(64),
            BTreeMap::from([(format!("{}.json", uuid::Uuid::new_v4()), "c".repeat(64))]),
        )
        .unwrap();
        (temp, fence)
    }

    #[test]
    fn approval_chain_binds_order_identity_and_exact_parent_bytes() {
        let (temp, fence) = fixture();
        assert!(verify_chain(temp.path(), &fence).unwrap().is_empty());
        let directory = temp.path().join("approvals");
        fs::create_dir(&directory).unwrap();
        let fence_hash = hash(&encode(&fence).unwrap());
        let mut record = Approval {
            version: 2,
            generation: 1,
            repair_id: fence.repair_id.clone(),
            fence_sha256: fence_hash.clone(),
            parent_sha256: fence_hash,
            preview_sha256: hash(b"{}"),
            settings_sha256: None,
            preview: serde_json::json!({}),
            settings: None,
        };
        let first = encode(&record).unwrap();
        write_new(&directory.join("approved-0001.json"), &first).unwrap();
        assert_eq!(verify_chain(temp.path(), &fence).unwrap().len(), 1);
        let mut changed_fence = fence.clone();
        changed_fence.evidence_manifest_sha256 = "e".repeat(64);
        assert!(verify_chain(temp.path(), &changed_fence).is_err());
        record.version = 3;
        fs::write(
            directory.join("approved-0001.json"),
            encode(&record).unwrap(),
        )
        .unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
        record.version = 2;
        fs::write(directory.join("approved-0001.json"), &first).unwrap();
        record.generation = 2;
        record.parent_sha256 = hash(&first);
        let second = directory.join("approved-0002.json");
        write_new(&second, &encode(&record).unwrap()).unwrap();
        assert_eq!(verify_chain(temp.path(), &fence).unwrap().len(), 2);
        // Equivalent JSON with changed bytes also invalidates the next link.
        fs::write(
            directory.join("approved-0001.json"),
            [first.as_slice(), b"\n"].concat(),
        )
        .unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
        fs::write(directory.join("approved-0001.json"), &first).unwrap();
        record.repair_id = uuid::Uuid::new_v4().to_string();
        fs::write(&second, encode(&record).unwrap()).unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
        fs::remove_file(second).unwrap();
        fs::rename(
            directory.join("approved-0001.json"),
            directory.join("approved-0002.json"),
        )
        .unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
    }

    #[test]
    fn staging_is_not_approval_and_unknown_or_oversized_evidence_blocks() {
        let (temp, fence) = fixture();
        let directory = temp.path().join("approvals");
        fs::create_dir(&directory).unwrap();
        write_new(
            &directory.join(format!("stage-{}", uuid::Uuid::new_v4())),
            b"interrupted",
        )
        .unwrap();
        assert!(verify_chain(temp.path(), &fence).unwrap().is_empty());
        let unknown = directory.join("head.json");
        fs::write(&unknown, b"{}").unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
        fs::remove_file(unknown).unwrap();
        fs::write(
            directory.join(format!("stage-{}", uuid::Uuid::new_v4())),
            vec![0; MAX_APPROVAL_BYTES as usize + 1],
        )
        .unwrap();
        assert!(verify_chain(temp.path(), &fence).is_err());
    }
}
