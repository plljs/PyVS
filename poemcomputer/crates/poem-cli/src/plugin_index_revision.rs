//! Cooperative installed-index ownership. Callers hold the common store OS
//! lease. A journal must durably authorize each intent before `publish` runs.
//! This detects cooperating writer ABA; it is not OS-user tamper protection.
use poem_i18n::t;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path},
};
use uuid::Uuid;

const INDEX: &str = "installed_plugins.json";
const REVISION: &str = ".plugin-index-revision.json";
const MAX_INDEX: usize = 4 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub digest: Option<String>,
    pub token: String,
}
pub(crate) struct Capture {
    pub state: Snapshot,
    pub bytes: Option<Vec<u8>>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    version: u32,
    token: String,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(crate) fn valid(state: &Snapshot, initial_allowed: bool) -> bool {
    (initial_allowed && state.token == "initial" || Uuid::parse_str(&state.token).is_ok())
        && state.digest.as_deref().is_none_or(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
}
fn conflict() -> String {
    "index_ownership_conflict: installed index bytes or cooperative writer revision changed; no speculative overwrite".into()
}
fn unsafe_metadata(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn checked(root: &Path, path: &Path) -> Result<()> {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || path.parent() != Some(root)
        || path.as_os_str().as_encoded_bytes().len() > 32768
    {
        return Err(t("cli.pluginIndexRevision.invalidOwnershipPath"));
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if unsafe_metadata(&metadata) => {
                return Err(t("cli.pluginIndexRevision.reparsePoints"));
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && ancestor == path => (),
            Err(error) => return Err(error.to_string()),
        }
    }
    if !root.is_dir() {
        return Err(t("cli.pluginIndexRevision.storeMissing"));
    }
    Ok(())
}
fn read(root: &Path, path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    checked(root, path)?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(t("cli.pluginIndexRevision.metadataNotRegularFile"));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(t("cli.pluginIndexRevision.metadataOverBudget"));
    }
    Ok(Some(bytes))
}
fn revision(root: &Path) -> Result<String> {
    let Some(bytes) = read(root, &root.join(REVISION), 1024)? else {
        return Ok("initial".into());
    };
    let record: Revision = serde_json::from_slice(&bytes)
        .map_err(|_| t("cli.pluginIndexRevision.revisionsDamaged"))?;
    if record.version != 1 || Uuid::parse_str(&record.token).is_err() {
        return Err(t("cli.pluginIndexRevision.invalidRevision"));
    }
    Ok(record.token)
}
pub(crate) fn capture(root: &Path) -> Result<Capture> {
    for _ in 0..3 {
        let token = revision(root)?;
        let bytes = read(root, &root.join(INDEX), MAX_INDEX)?;
        if revision(root)? == token {
            return Ok(Capture {
                state: Snapshot {
                    digest: bytes.as_deref().map(hash),
                    token,
                },
                bytes,
            });
        }
    }
    Err(t("cli.pluginIndexRevision.revisionChangedWhileReading"))
}
pub(crate) fn snapshot(root: &Path) -> Result<Snapshot> {
    Ok(capture(root)?.state)
}
pub(crate) fn prepare(bytes: Option<&[u8]>) -> Result<Snapshot> {
    if bytes.is_some_and(|value| value.len() > MAX_INDEX) {
        return Err(t("cli.pluginIndexRevision.publishOverBudget"));
    }
    Ok(Snapshot {
        digest: bytes.map(hash),
        token: Uuid::new_v4().to_string(),
    })
}
pub(crate) fn verify_owned(
    root: &Path,
    before: &Snapshot,
    writes: &[Snapshot],
) -> Result<Snapshot> {
    if !valid(before, true) || writes.len() > 32 || writes.iter().any(|state| !valid(state, false))
    {
        return Err(t("cli.pluginIndexRevision.invalidSnapshots"));
    }
    let current = snapshot(root)?;
    if current == *before {
        return Ok(current);
    }
    // Revision-first interrupted writes can pair an authorized new token with
    // any value owned by this journal. An old token never owns new data.
    if writes.iter().any(|state| state.token == current.token)
        && (current.digest == before.digest
            || writes.iter().any(|state| state.digest == current.digest))
    {
        return Ok(current);
    }
    Err(conflict())
}
pub(crate) fn publish(
    root: &Path,
    before: &Snapshot,
    writes: &[Snapshot],
    next: &Snapshot,
    bytes: Option<&[u8]>,
    after_revision: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !writes.contains(next)
        || !valid(next, false)
        || bytes.is_some_and(|value| value.len() > MAX_INDEX)
        || bytes.map(hash) != next.digest
    {
        return Err(t("cli.pluginIndexRevision.writeIntentUnauthorized"));
    }
    verify_owned(root, before, writes)?;
    let revision_path = root.join(REVISION);
    checked(root, &revision_path)?;
    let revision = serde_json::to_vec(&Revision {
        version: 1,
        token: next.token.clone(),
    })
    .map_err(|e| e.to_string())?;
    poem_config::private_file::write_atomic(&revision_path, &revision)
        .map_err(|e| e.to_string())?;
    after_revision()?;
    let index = root.join(INDEX);
    checked(root, &index)?;
    if let Some(bytes) = bytes {
        poem_config::private_file::write_atomic(&index, bytes).map_err(|e| e.to_string())?;
    } else {
        match fs::remove_file(index) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "plugin_index_revision_tests.rs"]
mod tests;
