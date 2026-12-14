//! Host-written receipt carried inside the same directory transaction as a package.
//! It is operational provenance, not an OS-user tamper-proof attestation.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
pub const FILE_NAME: &str = ".poem-install-receipt.json";
const MAX_BYTES: u64 = 16 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Directory {
        source_id: String,
    },
    LocalArchive {
        archive_sha256: String,
    },
    VerifiedMarketplace {
        archive_sha256: String,
        key_fingerprint: String,
        origin_id: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub version: u32,
    pub plugin_id: String,
    pub plugin_version: String,
    pub content_sha256: String,
    pub source: Source,
}
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
/// Capture the receipt around prompt loading so cached text cannot silently acquire
/// the provenance of a subsequently installed version. Authentication remains a host duty.
pub(crate) fn bind_loaded_skills(
    root: &Path,
    load: impl FnOnce() -> Result<Vec<poem_skills::Skill>, crate::PluginError>,
) -> Result<Vec<poem_skills::Skill>, crate::PluginError> {
    let before = read(root).map_err(crate::package::invalid)?;
    let mut skills = load()?;
    let after = read(root).map_err(crate::package::invalid)?;
    if before != after {
        return Err(crate::package::invalid(
            "Plugin source changed while loading prompts; reload the catalog",
        ));
    }
    let revision = before
        .as_ref()
        .map(|receipt| serde_json::to_vec(receipt).map(|bytes| digest(&bytes)))
        .transpose()
        .map_err(|_| crate::package::invalid("Unable to bind plugin prompt source"))?;
    for skill in &mut skills {
        if let Some(metadata) = &mut skill.plugin {
            metadata.source_revision = revision.clone();
        }
    }
    Ok(skills)
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
impl Source {
    pub fn directory(path: &Path) -> Result<Self, String> {
        Ok(Self::Directory {
            source_id: digest(crate::identity::workspace_key(path)?.as_bytes()),
        })
    }
    pub fn check(&self, policy: &crate::source_policy::Policy) -> Result<(), String> {
        match self {
            Self::Directory { source_id } => {
                if !valid_hash(source_id) {
                    return Err("Invalid directory source receipt".into());
                }
            }
            Self::LocalArchive { archive_sha256 } => {
                if !valid_hash(archive_sha256) {
                    return Err("Invalid archive source receipt".into());
                }
                policy.check_package(archive_sha256)?;
            }
            Self::VerifiedMarketplace {
                archive_sha256,
                key_fingerprint,
                origin_id,
            } => {
                if ![archive_sha256, key_fingerprint, origin_id]
                    .iter()
                    .all(|value| valid_hash(value))
                {
                    return Err("Invalid marketplace source receipt".into());
                }
                policy.check_package(archive_sha256)?;
                policy.check_source(origin_id)?;
                if policy.revoked_keys.contains(key_fingerprint) {
                    return Err("Installed plugin signing key has been revoked".into());
                }
            }
        }
        Ok(())
    }
}
pub fn write(
    root: &Path,
    id: &str,
    version: &str,
    fingerprint: &str,
    source: Source,
) -> Result<(), String> {
    if id.is_empty() || id.len() > 512 || version.len() > 128 || !valid_hash(fingerprint) {
        return Err("Invalid install receipt identity".into());
    }
    source.check(&crate::source_policy::snapshot(&crate::source_policy::default_path())?.policy)?;
    let receipt = Receipt {
        version: 1,
        plugin_id: id.into(),
        plugin_version: version.into(),
        content_sha256: fingerprint.into(),
        source,
    };
    let bytes = serde_json::to_vec(&receipt).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Install receipt exceeds budget".into());
    }
    poem_config::private_file::write_atomic(&root.join(FILE_NAME), &bytes)
        .map_err(|e| e.to_string())
}
pub fn read(root: &Path) -> Result<Option<Receipt>, String> {
    let path = root.join(FILE_NAME);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            return Err("Unsafe install receipt".into());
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
        return Err("Install receipt exceeds budget".into());
    }
    let receipt: Receipt = serde_json::from_slice(&bytes)
        .map_err(|_| "Install receipt is damaged; reinstall from the intended source")?;
    if receipt.version != 1
        || receipt.plugin_id.is_empty()
        || receipt.plugin_id.len() > 512
        || receipt.plugin_version.len() > 128
        || !valid_hash(&receipt.content_sha256)
    {
        return Err("Invalid install receipt".into());
    }
    Ok(Some(receipt))
}
pub fn verify(
    root: &Path,
    id: &str,
    version: &str,
    fingerprint: &str,
) -> Result<Option<Receipt>, String> {
    let Some(receipt) = read(root)? else {
        return Ok(None);
    };
    if receipt.plugin_id != id
        || receipt.plugin_version != version
        || receipt.content_sha256 != fingerprint
    {
        return Err("Installed plugin content or identity differs from its host receipt; reinstall before execution".into());
    }
    receipt
        .source
        .check(&crate::source_policy::snapshot(&crate::source_policy::default_path())?.policy)?;
    Ok(Some(receipt))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_loading_rejects_receipt_replacement() {
        let root = tempfile::tempdir().unwrap();
        let receipt = Receipt {
            version: 1,
            plugin_id: "prompt".into(),
            plugin_version: "1.0.0".into(),
            content_sha256: "a".repeat(64),
            source: Source::LocalArchive {
                archive_sha256: "b".repeat(64),
            },
        };
        let path = root.path().join(FILE_NAME);
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let result = bind_loaded_skills(root.path(), || {
            let mut replacement = receipt.clone();
            replacement.plugin_version = "2.0.0".into();
            std::fs::write(&path, serde_json::to_vec(&replacement).unwrap()).unwrap();
            Ok(vec![])
        });
        assert!(result.is_err());
    }
    #[test]
    fn prompt_loading_rejects_receipt_appearing_mid_load() {
        let root = tempfile::tempdir().unwrap();
        let result = bind_loaded_skills(root.path(), || {
            let receipt = Receipt {
                version: 1,
                plugin_id: "prompt".into(),
                plugin_version: "1.0.0".into(),
                content_sha256: "a".repeat(64),
                source: Source::LocalArchive {
                    archive_sha256: "b".repeat(64),
                },
            };
            std::fs::write(
                root.path().join(FILE_NAME),
                serde_json::to_vec(&receipt).unwrap(),
            )
            .unwrap();
            Ok(vec![])
        });
        assert!(result.is_err());
    }
    #[test]
    fn archive_and_key_revocation_are_checked_without_trusting_publisher_labels() {
        let source = Source::VerifiedMarketplace {
            archive_sha256: "a".repeat(64),
            key_fingerprint: "b".repeat(64),
            origin_id: "c".repeat(64),
        };
        let mut policy = crate::source_policy::Policy::default();
        assert!(source.check(&policy).is_ok());
        policy.revoked_keys.insert("b".repeat(64));
        assert!(source.check(&policy).is_err());
        policy.revoked_keys.clear();
        policy.revoked_packages.insert("a".repeat(64));
        assert!(source.check(&policy).is_err());
    }
    #[test]
    fn missing_or_damaged_receipt_is_distinguished_without_allocating() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("missing");
        assert!(read(&root).unwrap().is_none());
        assert!(!root.exists());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(FILE_NAME), b"damaged").unwrap();
        assert!(read(&root).is_err());
    }
}
