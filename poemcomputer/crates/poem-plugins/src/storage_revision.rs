//! Bounded per-key writer identities. The caller holds storage's global OS lock.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, path::Path};

const MAX_ENTRIES: usize = 4096;
const MAX_BYTES: u64 = 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    sequence: u64,
    token: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Revisions {
    version: u32,
    sequence: u64,
    floor: String,
    entries: BTreeMap<String, Entry>,
}
impl Default for Revisions {
    fn default() -> Self {
        Self {
            version: 1,
            sequence: 0,
            floor: "initial".into(),
            entries: BTreeMap::new(),
        }
    }
}
#[cfg(test)]
mod migration_pruning_tests {
    use super::*;
    #[test]
    fn pending_namespace_writer_survives_pruning_but_retained_backup_does_not_pin_it() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let name = "a".repeat(64);
        let ns = base.join(&name);
        let directory = base.join(".storage-migrations").join(&name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("pending.json"), b"pending").unwrap();
        let pinned = crate::storage::migration::namespace_revision_key(&ns);
        let mut revisions = Revisions::default();
        revisions.sequence = MAX_ENTRIES as u64;
        revisions.entries.insert(
            pinned.clone(),
            Entry {
                sequence: 0,
                token: uuid::Uuid::new_v4().to_string(),
            },
        );
        for index in 0..MAX_ENTRIES - 1 {
            revisions.entries.insert(
                format!("{index:064x}"),
                Entry {
                    sequence: index as u64 + 1,
                    token: uuid::Uuid::new_v4().to_string(),
                },
            );
        }
        revisions
            .publish(base, "f".repeat(64), uuid::Uuid::new_v4().to_string())
            .unwrap();
        assert!(revisions.explicit_token(&pinned).is_some());
        std::fs::rename(
            directory.join("pending.json"),
            directory.join("backup.json"),
        )
        .unwrap();
        revisions
            .publish(base, "e".repeat(64), uuid::Uuid::new_v4().to_string())
            .unwrap();
        assert!(revisions.explicit_token(&pinned).is_none());
    }
}
pub(super) fn path(base: &Path) -> std::path::PathBuf {
    base.join(".storage-revisions.json")
}
pub(super) fn valid_token(token: &str) -> bool {
    token == "initial" || uuid::Uuid::parse_str(token).is_ok()
}
impl Revisions {
    pub fn load(base: &Path) -> Result<Self, String> {
        let path = path(base);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                return Err("Unsafe storage revision file".into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.to_string()),
            _ => {}
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(|e| e.to_string())?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Storage revision metadata exceeds budget".into());
        }
        let state: Self = serde_json::from_slice(&bytes)
            .map_err(|_| "Storage revisions are damaged; preserve data for recovery")?;
        if state.version != 1
            || state.entries.len() > MAX_ENTRIES
            || !valid_token(&state.floor)
            || state.entries.iter().any(|(key, entry)| {
                key.len() != 64
                    || !key.bytes().all(|b| b.is_ascii_hexdigit())
                    || entry.sequence > state.sequence
                    || uuid::Uuid::parse_str(&entry.token).is_err()
            })
        {
            return Err("Invalid storage revisions".into());
        }
        Ok(state)
    }
    pub fn token(&self, key: &str) -> String {
        self.entries
            .get(key)
            .map(|entry| entry.token.clone())
            .unwrap_or_else(|| self.floor.clone())
    }
    pub fn explicit_token(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(|entry| entry.token.as_str())
    }
    pub fn advance(&mut self, base: &Path, key: String) -> Result<String, String> {
        self.publish(base, key, uuid::Uuid::new_v4().to_string())
    }
    pub fn publish(&mut self, base: &Path, key: String, token: String) -> Result<String, String> {
        if uuid::Uuid::parse_str(&token).is_err() {
            return Err("Invalid prepared storage writer token".into());
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or("Storage revision sequence exhausted")?;
        self.entries.insert(
            key,
            Entry {
                sequence: self.sequence,
                token: token.clone(),
            },
        );
        let protected = if self.entries.len() > MAX_ENTRIES {
            crate::storage::migration::protected_namespace_revision_keys(base)?
        } else {
            Default::default()
        };
        while self.entries.len() > MAX_ENTRIES {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| !protected.contains(*key))
                .min_by_key(|(_, entry)| entry.sequence)
                .ok_or("Storage revision pruning cannot evict active migration writers")?
                .0
                .clone();
            self.entries.remove(&oldest);
            self.floor = uuid::Uuid::new_v4().to_string();
        }
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Storage revision metadata exceeds budget".into());
        }
        // Ownership is durable before the value rename/removal. A failed value
        // write conservatively invalidates older snapshots instead of reusing them.
        poem_config::private_file::write_atomic(&path(base), &bytes).map_err(|e| e.to_string())?;
        Ok(token)
    }
}
