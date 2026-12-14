//! Offline verification of archive bytes against host-selected signing policy.
//! The signature authenticates bytes, not publisher labels or manifest identity.
use crate::{
    install_receipt::{Source, digest},
    source_policy,
};
use base64::{Engine as _, engine::general_purpose};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::path::Path;

pub struct MarketplaceArtifact<'a> {
    pub plugin_id: &'a str,
    pub plugin_version: &'a str,
    pub sha256: &'a str,
    pub signature: &'a str,
    pub signature_algorithm: &'a str,
    pub signing_key_id: &'a str,
    pub source_url: &'a str,
}

/// Opaque, non-serializable evidence. Identity is an expected binding: the host
/// must also compare the extracted manifest against this identity before commit.
#[derive(Debug)]
pub struct VerifiedArtifact {
    plugin_id: String,
    plugin_version: String,
    archive_sha256: String,
    key_fingerprint: String,
    source_id: String,
    policy_revision: String,
}

/// Policy source IDs are SHA-256 of the canonical URL string. Credentials,
/// fragments and queries are forbidden; distinct repository paths stay distinct.
pub fn marketplace_source_id(value: &str) -> Result<String, String> {
    if value.len() > 4096 {
        return Err("Marketplace source URL exceeds budget".into());
    }
    let url = url::Url::parse(value).map_err(|_| "Invalid marketplace source URL")?;
    let local = url
        .host_str()
        .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"));
    if url.host_str().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Marketplace source requires HTTPS (or localhost HTTP) without credentials, query or fragment".into());
    }
    Ok(digest(url.as_str().as_bytes()))
}

fn check_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() as u64 > crate::pvix::MAX_PVIX_BYTES {
        return Err("Plugin archive is empty or exceeds verification budget".into());
    }
    Ok(())
}

pub fn verify_marketplace_bytes(
    bytes: &[u8],
    info: &MarketplaceArtifact<'_>,
    policy_path: &Path,
) -> Result<VerifiedArtifact, String> {
    check_bytes(bytes)?;
    if info.plugin_id.is_empty()
        || info.plugin_id.len() > 512
        || info.plugin_version.is_empty()
        || info.plugin_version.len() > 128
        || info.plugin_id.chars().any(char::is_control)
        || info.plugin_version.chars().any(char::is_control)
    {
        return Err("Invalid expected plugin identity".into());
    }
    crate::manifest::parse_plugin_version(info.plugin_version).map_err(|e| e.to_string())?;
    if info.sha256.len() != 64
        || !info.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || digest(bytes) != info.sha256.to_ascii_lowercase()
    {
        return Err("Plugin archive SHA-256 mismatch or invalid digest".into());
    }
    if !info.signature_algorithm.eq_ignore_ascii_case("ed25519")
        || info.signature_algorithm.len() > 32
        || info.signature.len() > 128
        || info.signing_key_id.len() != 64
    {
        return Err("Invalid plugin signing metadata".into());
    }
    let source_id = marketplace_source_id(info.source_url)?;
    let snapshot = source_policy::snapshot(policy_path)?;
    let archive_sha256 = digest(bytes);
    snapshot.policy.check_package(&archive_sha256)?;
    snapshot.policy.check_source(&source_id)?;
    // Explicit policy pins only. No caller-provided or legacy fallback key.
    let key = snapshot
        .policy
        .signing_key(Some(info.signing_key_id), &[])?;
    let signature = general_purpose::STANDARD
        .decode(info.signature)
        .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(info.signature))
        .map_err(|_| "Invalid plugin signature encoding")?;
    if signature.len() != 64 {
        return Err("Ed25519 signature must contain 64 bytes".into());
    }
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(bytes, &signature)
        .map_err(|_| "Plugin archive Ed25519 signature verification failed")?;
    Ok(VerifiedArtifact {
        plugin_id: info.plugin_id.into(),
        plugin_version: info.plugin_version.into(),
        archive_sha256,
        key_fingerprint: digest(&key),
        source_id,
        policy_revision: snapshot.revision,
    })
}

impl VerifiedArtifact {
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }
    pub fn plugin_version(&self) -> &str {
        &self.plugin_version
    }
    pub fn archive_sha256(&self) -> &str {
        &self.archive_sha256
    }
    pub fn key_fingerprint(&self) -> &str {
        &self.key_fingerprint
    }
    pub fn source_policy_revision(&self) -> &str {
        &self.policy_revision
    }

    /// Revalidate the bytes actually consumed by extraction, the extracted
    /// manifest identity, the locked source and the authoritative current policy.
    /// Returned Source is operational receipt data, never standalone proof.
    pub fn recheck(
        &self,
        bytes: &[u8],
        plugin_id: &str,
        plugin_version: &str,
        source_url: &str,
        policy_path: &Path,
    ) -> Result<Source, String> {
        check_bytes(bytes)?;
        if plugin_id != self.plugin_id
            || plugin_version != self.plugin_version
            || marketplace_source_id(source_url)? != self.source_id
            || digest(bytes) != self.archive_sha256
        {
            return Err("Verified plugin artifact identity, source or bytes changed".into());
        }
        let current = source_policy::snapshot(policy_path)?;
        current.policy.check_package(&self.archive_sha256)?;
        current.policy.check_source(&self.source_id)?;
        if current.policy.revoked_keys.contains(&self.key_fingerprint) {
            return Err("Plugin signing key has been revoked".into());
        }
        if current.revision != self.policy_revision {
            return Err("Plugin source policy changed; verify the archive again".into());
        }
        Ok(Source::VerifiedMarketplace {
            archive_sha256: self.archive_sha256.clone(),
            key_fingerprint: self.key_fingerprint.clone(),
            origin_id: self.source_id.clone(),
        })
    }
}

/// Extract the same bounded bytes used for signature verification. The caller
/// supplies an owned empty directory and must compare the discovered manifest
/// with its proof before granting install provenance.
/// A manifest at a package root owns its subtree; nested manifests beneath that
/// root are package contents, while multiple independent wrapper roots fail.
pub fn extract_marketplace_archive(
    bytes: &[u8],
    destination: &Path,
) -> Result<std::path::PathBuf, String> {
    use std::io::{Cursor, Read, Write};
    check_bytes(bytes)?;
    if !destination.is_dir()
        || std::fs::symlink_metadata(destination)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        || std::fs::read_dir(destination)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("Marketplace extraction requires an owned empty directory".into());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > 10_000 {
        return Err("Marketplace archive exceeds entry budget".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let normalized =
            crate::pvix::normalize_zip_path(entry.name()).map_err(|e| e.to_string())?;
        if !names.insert(normalized.to_ascii_lowercase()) {
            return Err("Marketplace archive contains duplicate paths".into());
        }
    }
    // A present PVIX header commits to PVIX validation, including malformed or
    // wrongly cased headers. Never downgrade an invalid PVIX to an ordinary ZIP.
    if names.contains(crate::pvix::PVIX_MANIFEST) {
        let mut snapshot = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        snapshot.write_all(bytes).map_err(|e| e.to_string())?;
        snapshot.flush().map_err(|e| e.to_string())?;
        crate::pvix::extract_archive(snapshot.path(), destination).map_err(|e| e.to_string())?;
        return Ok(destination.to_path_buf());
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let relative = std::path::PathBuf::from(
            crate::pvix::normalize_zip_path(entry.name()).map_err(|e| e.to_string())?,
        );
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(
                "Marketplace archive contains duplicate, unsafe or symbolic-link paths".into(),
            );
        }
        total = total
            .checked_add(entry.size())
            .ok_or("Marketplace expanded size overflow")?;
        if total > crate::pvix::MAX_PVIX_BYTES {
            return Err("Marketplace expanded archive exceeds budget".into());
        }
        let output = destination.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(output).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .map_err(|e| e.to_string())?;
        let expected = entry.size();
        let copied = std::io::copy(
            &mut entry.by_ref().take(expected.saturating_add(1)),
            &mut file,
        )
        .map_err(|e| e.to_string())?;
        if copied != expected {
            return Err("Marketplace archive entry size changed during extraction".into());
        }
    }
    fn find(
        root: &Path,
        depth: usize,
        visited: &mut usize,
        roots: &mut Vec<std::path::PathBuf>,
    ) -> Result<(), String> {
        *visited += 1;
        if *visited > 10_001 {
            return Err("Marketplace root search exceeds budget".into());
        }
        if depth > 4 {
            return Ok(());
        }
        if [
            "plugin.json",
            "plugin.toml",
            ".poem-plugin/plugin.json",
            ".codex-plugin/plugin.json",
            ".claude-plugin/plugin.json",
            "SKILL.md",
        ]
        .iter()
        .any(|name| root.join(name).is_file())
        {
            roots.push(root.to_path_buf());
            return Ok(());
        }
        for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                find(&entry.path(), depth + 1, visited, roots)?;
            }
        }
        Ok(())
    }
    let mut roots = vec![];
    find(destination, 0, &mut 0, &mut roots)?;
    if roots.len() != 1 {
        return Err("Marketplace archive must contain exactly one plugin root".into());
    }
    Ok(roots.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    fn zip_fixture(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn damaged_pvix_header_cannot_downgrade_to_plain_zip() {
        for header in ["pvix.json", "PVIX.JSON"] {
            let bytes = zip_fixture(&[
                (header, b"damaged"),
                ("plugin.json", br#"{"id":"ordinary","version":"1.0.0"}"#),
            ]);
            let destination = tempfile::tempdir().unwrap();
            assert!(extract_marketplace_archive(&bytes, destination.path()).is_err());
            assert!(
                std::fs::read_dir(destination.path())
                    .unwrap()
                    .next()
                    .is_none()
            );
        }
    }
    #[test]
    fn ordinary_zip_uses_portable_pvix_path_validation_before_extraction() {
        for name in [
            "payload:stream",
            "CON.txt",
            "LPT1",
            "trailing.",
            "trailing ",
            "dir/NUL.json",
            "../escape",
            "C:/payload",
            "dir\\..\\escape",
        ] {
            let bytes = zip_fixture(&[
                ("plugin.json", br#"{"id":"ordinary","version":"1.0.0"}"#),
                (name, b"unsafe"),
            ]);
            let destination = tempfile::tempdir().unwrap();
            assert!(
                extract_marketplace_archive(&bytes, destination.path()).is_err(),
                "accepted {name}"
            );
            assert!(
                std::fs::read_dir(destination.path())
                    .unwrap()
                    .next()
                    .is_none(),
                "wrote files before rejecting {name}"
            );
        }
    }
    fn fixture() -> (tempfile::TempDir, Ed25519KeyPair, String) {
        let temp = tempfile::tempdir().unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let id = digest(key.public_key().as_ref());
        let mut policy = source_policy::Policy::default();
        policy.keys.insert(
            id.clone(),
            key.public_key()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        std::fs::write(
            temp.path().join("policy.json"),
            serde_json::to_vec(&policy).unwrap(),
        )
        .unwrap();
        (temp, key, id)
    }
    fn info<'a>(id: &'a str, hash: &'a str, signature: &'a str) -> MarketplaceArtifact<'a> {
        MarketplaceArtifact {
            plugin_id: "test@market",
            plugin_version: "1.0.0",
            sha256: hash,
            signature,
            signature_algorithm: "ed25519",
            signing_key_id: id,
            source_url: "https://example.org/plugins",
        }
    }
    #[test]
    fn proof_binds_actual_bytes_manifest_identity_and_source() {
        let (temp, key, id) = fixture();
        let path = temp.path().join("policy.json");
        let bytes = b"archive";
        let hash = digest(bytes);
        let signature = general_purpose::STANDARD.encode(key.sign(bytes));
        let proof = verify_marketplace_bytes(bytes, &info(&id, &hash, &signature), &path).unwrap();
        assert!(
            proof
                .recheck(
                    bytes,
                    "test@market",
                    "1.0.0",
                    "https://example.org/plugins",
                    &path
                )
                .is_ok()
        );
        assert!(
            proof
                .recheck(
                    b"changed",
                    "test@market",
                    "1.0.0",
                    "https://example.org/plugins",
                    &path
                )
                .is_err()
        );
        assert!(
            proof
                .recheck(
                    bytes,
                    "other@market",
                    "1.0.0",
                    "https://example.org/plugins",
                    &path
                )
                .is_err()
        );
        assert!(
            proof
                .recheck(
                    bytes,
                    "test@market",
                    "1.0.0",
                    "https://other.org/plugins",
                    &path
                )
                .is_err()
        );
    }
    #[test]
    fn digest_and_real_signature_and_explicit_pin_are_required() {
        let (temp, key, id) = fixture();
        let path = temp.path().join("policy.json");
        let hash = digest(b"archive");
        let signature = general_purpose::STANDARD.encode(key.sign(b"other"));
        assert!(
            verify_marketplace_bytes(b"archive", &info(&id, &hash, &signature), &path).is_err()
        );
        let signature = general_purpose::STANDARD.encode(key.sign(b"archive"));
        assert!(
            verify_marketplace_bytes(b"tampered", &info(&id, &hash, &signature), &path).is_err()
        );
        assert!(
            verify_marketplace_bytes(b"archive", &info(&"a".repeat(64), &hash, &signature), &path)
                .is_err()
        );
    }
    #[test]
    fn policy_mutation_and_each_revocation_invalidate_proof() {
        let (temp, key, id) = fixture();
        let path = temp.path().join("policy.json");
        let bytes = b"archive";
        let hash = digest(bytes);
        let signature = general_purpose::STANDARD.encode(key.sign(bytes));
        let original = std::fs::read(&path).unwrap();
        for kind in 0..4 {
            std::fs::write(&path, &original).unwrap();
            let proof =
                verify_marketplace_bytes(bytes, &info(&id, &hash, &signature), &path).unwrap();
            let mut policy: source_policy::Policy = serde_json::from_slice(&original).unwrap();
            match kind {
                0 => {
                    policy.revoked_keys.insert(id.clone());
                }
                1 => {
                    policy.revoked_packages.insert(hash.clone());
                }
                2 => {
                    policy
                        .revoked_sources
                        .insert(marketplace_source_id("https://example.org/plugins").unwrap());
                }
                _ => {
                    policy.revoked_packages.insert("a".repeat(64));
                }
            }
            std::fs::write(&path, serde_json::to_vec(&policy).unwrap()).unwrap();
            assert!(
                proof
                    .recheck(
                        bytes,
                        "test@market",
                        "1.0.0",
                        "https://example.org/plugins",
                        &path
                    )
                    .is_err()
            );
            if kind < 3 {
                assert!(
                    verify_marketplace_bytes(bytes, &info(&id, &hash, &signature), &path).is_err()
                );
            }
        }
    }
    #[test]
    fn source_normalization_is_bounded_and_rejects_ambiguous_credentials() {
        assert_eq!(
            marketplace_source_id("https://EXAMPLE.org:443/plugins").unwrap(),
            marketplace_source_id("https://example.org/plugins").unwrap()
        );
        for source in [
            "file:///archive",
            "https://user@example.org",
            "https://example.org/?token=secret",
            "http://example.org/",
        ] {
            assert!(marketplace_source_id(source).is_err());
        }
    }
}
