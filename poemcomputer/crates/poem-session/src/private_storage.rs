//! Authenticated local session records. The installation key lives in the OS vault.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::Path,
    sync::{Mutex, OnceLock},
};
const PREFIX: &str = "POEM-SEALED-1:";

fn key() -> io::Result<aead::LessSafeKey> {
    static KEY: OnceLock<Mutex<Option<Vec<u8>>>> = OnceLock::new();
    let mut guard = KEY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map_err(|_| io::Error::other("session key lock"))?;
    if guard.is_none() {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(std::env::temp_dir().join("poem-session-key-v1.lock"))?;
        lock.lock()?;
        let vault = poem_config::secure_storage::SecureStorage::new();
        let bytes = match vault
            .retrieve_named("session-storage-v1")
            .map_err(io::Error::other)?
        {
            Some(encoded) => STANDARD.decode(encoded).map_err(io::Error::other)?,
            None => {
                let mut bytes = [0u8; 32];
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| io::Error::other("session key randomness"))?;
                vault
                    .store_named("session-storage-v1", &STANDARD.encode(bytes))
                    .map_err(io::Error::other)?;
                bytes.to_vec()
            }
        };
        *guard = Some(bytes);
    }
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, guard.as_ref().unwrap())
            .map_err(|_| io::Error::other("invalid session key"))?,
    ))
}

fn identity(path: &Path) -> String {
    // Stable across cache relocation, bound to session and record type.
    format!(
        "{}/{}",
        path.parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy(),
        path.file_name().unwrap_or_default().to_string_lossy()
    )
}
pub(crate) fn protected(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some(
            "transcript.poemai.txt"
                | "transcript.jsonl"
                | "events.v1.jsonl"
                | "metadata.json"
                | "history.json"
                | "session-summaries.json"
                | "bundle.v1.json"
        )
    )
}

pub(crate) fn seal(path: &Path, plain: &[u8]) -> io::Result<Vec<u8>> {
    if !protected(path) || crate::root_registry::is_test_process() {
        return Ok(plain.to_vec());
    }
    seal_with_key(path, plain, &key()?)
}
fn seal_with_key(path: &Path, plain: &[u8], key: &aead::LessSafeKey) -> io::Result<Vec<u8>> {
    let mut nonce = [0u8; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| io::Error::other("session nonce randomness"))?;
    let mut bytes = plain.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(identity(path).as_bytes()),
        &mut bytes,
    )
    .map_err(|_| io::Error::other("session encryption failed"))?;
    let mut data = nonce.to_vec();
    data.extend(bytes);
    Ok(format!("{PREFIX}{}", STANDARD.encode(data)).into_bytes())
}
pub(crate) fn open(path: &Path, bytes: &[u8]) -> io::Result<Vec<u8>> {
    if !bytes.starts_with(PREFIX.as_bytes()) {
        return Ok(bytes.to_vec());
    }
    open_with_key(path, bytes, &key()?)
}
fn open_with_key(path: &Path, bytes: &[u8], key: &aead::LessSafeKey) -> io::Result<Vec<u8>> {
    let encoded = bytes
        .strip_prefix(PREFIX.as_bytes())
        .ok_or_else(|| io::Error::other("missing encrypted envelope"))?;
    let mut data = STANDARD.decode(encoded).map_err(io::Error::other)?;
    if data.len() < 28 {
        return Err(io::Error::other("truncated encrypted session"));
    }
    let nonce: [u8; 12] = data[..12].try_into().unwrap();
    key.open_in_place(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(identity(path).as_bytes()),
        &mut data[12..],
    )
    .map(|plain| plain.to_vec())
    .map_err(|_| io::Error::other("session integrity check failed"))
}
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    let _lock = lock_path(path)?;
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(open(path, &bytes)?).map_err(io::Error::other)?;
    if protected(path)
        && !crate::root_registry::is_test_process()
        && !bytes.starts_with(PREFIX.as_bytes())
    {
        let modified = std::fs::metadata(path)?.modified()?;
        write_text_locked(path, &text).map_err(io::Error::other)?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)?
            .set_modified(modified)?;
    }
    Ok(text)
}

/// Only for explicitly identified legacy GUI session snapshots, never arbitrary JSON.
pub fn read_legacy_snapshot(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    let _lock = lock_path(path)?;
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(open(path, &bytes)?).map_err(io::Error::other)?;
    if !crate::root_registry::is_test_process() && !bytes.starts_with(PREFIX.as_bytes()) {
        serde_json::from_str::<serde_json::Value>(&text).map_err(io::Error::other)?;
        let modified = std::fs::metadata(path)?.modified()?;
        let sealed = seal_with_key(path, text.as_bytes(), &key()?)?;
        if open(path, &sealed)? != text.as_bytes() {
            return Err(io::Error::other("legacy snapshot verification failed"));
        }
        crate::atomic_write_bytes(path, &sealed).map_err(io::Error::other)?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)?
            .set_modified(modified)?;
    }
    Ok(text)
}
pub fn write_text(path: impl AsRef<Path>, text: &str) -> Result<(), crate::SessionError> {
    let path = path.as_ref();
    let _lock = lock_path(path).map_err(|e| crate::SessionError::io("lock session file", e))?;
    write_text_locked(path, text)
}
fn write_text_locked(path: &Path, text: &str) -> Result<(), crate::SessionError> {
    let bytes =
        seal(path, text.as_bytes()).map_err(|e| crate::SessionError::io("encrypt session", e))?;
    if open(path, &bytes).map_err(|e| crate::SessionError::io("verify session encryption", e))?
        != text.as_bytes()
    {
        return Err(crate::SessionError::InvalidInput {
            reason: "encrypted session verification failed".into(),
        });
    }
    crate::atomic_write_bytes(path, &bytes)
}

pub(crate) fn lock_path(path: &Path) -> io::Result<std::fs::File> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let digest = format!(
        "{:x}",
        Sha256::digest(absolute.to_string_lossy().to_lowercase().as_bytes())
    );
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(std::env::temp_dir().join(format!("poem-private-{digest}.lock")))?;
    file.lock()?;
    Ok(file)
}

pub(crate) fn append_projection(
    path: &Path,
    content: &[u8],
    newline: bool,
) -> Result<(), crate::SessionError> {
    let _lock =
        lock_path(path).map_err(|e| crate::SessionError::io("lock session projection", e))?;
    let mut plain = match std::fs::read(path) {
        Ok(bytes) => open(path, &bytes)
            .map_err(|e| crate::SessionError::io("decrypt session projection", e))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(crate::SessionError::io("read session projection", e)),
    };
    plain.extend_from_slice(content);
    if newline {
        plain.push(b'\n');
    }
    let text = String::from_utf8(plain).map_err(|e| crate::SessionError::InvalidInput {
        reason: e.to_string(),
    })?;
    write_text_locked(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cipher(byte: u8) -> aead::LessSafeKey {
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &[byte; 32]).unwrap())
    }
    #[test]
    fn authenticated_records_reject_tamper_wrong_key_and_wrong_session() {
        let path = Path::new("sessions/alice/transcript.poemai.txt");
        let sealed = seal_with_key(path, b"private chat content", &cipher(7)).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("private chat content"));
        assert_eq!(
            open_with_key(path, &sealed, &cipher(7)).unwrap(),
            b"private chat content"
        );
        assert!(open_with_key(path, &sealed, &cipher(8)).is_err());
        assert!(
            open_with_key(
                Path::new("sessions/bob/transcript.poemai.txt"),
                &sealed,
                &cipher(7)
            )
            .is_err()
        );
        assert!(
            open_with_key(
                Path::new("sessions/alice/metadata.json"),
                &sealed,
                &cipher(7)
            )
            .is_err()
        );
        let mut damaged = sealed.clone();
        let end = damaged.len() - 3;
        damaged[end] ^= 1;
        assert!(open_with_key(path, &damaged, &cipher(7)).is_err());
        assert_ne!(
            sealed,
            seal_with_key(path, b"private chat content", &cipher(7)).unwrap()
        );
    }
}

/// Bounded to registered session directories; unrelated workspace files are untouched.
pub fn migrate_registered_sessions() {
    for root in crate::root_registry::roots() {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            {
                continue;
            }
            let dir = entry.path();
            for name in [
                "metadata.json",
                "transcript.poemai.txt",
                "transcript.jsonl",
                "history.json",
                "bundle.v1.json",
            ] {
                let path = dir.join(name);
                if path.is_file()
                    && !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
                {
                    if let Err(error) = read_to_string(&path) {
                        tracing::warn!(%error, "could not migrate a private session record; original retained");
                    }
                }
            }
            if let Err(error) =
                crate::SessionEventLog::new(dir.join("events.v1.jsonl")).encrypt_legacy_records()
            {
                tracing::warn!(%error, "could not migrate private session events; original retained");
            }
        }
    }
}
