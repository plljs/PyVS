use crate::{FileSessionStore, SessionError, SessionMetadata, Transcript, atomic_write_text};
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SESSION_BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionBundleV1 {
    pub schema_version: u32,
    pub session_id: String,
    pub transcript: Transcript,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub tool_schemas: Vec<Value>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub metadata: Value,
}

impl SessionBundleV1 {
    pub fn new(session_id: &SessionId, transcript: Transcript) -> Self {
        Self {
            schema_version: SESSION_BUNDLE_SCHEMA_VERSION,
            session_id: session_id.as_str().to_string(),
            transcript,
            system_prompt: None,
            tool_schemas: Vec::new(),
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            metadata: Value::Null,
        }
    }

    pub fn normalize(&mut self) {
        self.skills.sort();
        self.skills.dedup();
        self.mcp_servers.sort();
        self.mcp_servers.dedup();
    }

    pub fn validate(&self) -> Result<(), SessionError> {
        crate::root_registry::validate_storage_session_id(&self.session_id)
            .map_err(|reason| SessionError::InvalidInput { reason })?;
        if self.schema_version != SESSION_BUNDLE_SCHEMA_VERSION {
            return Err(SessionError::InvalidInput {
                reason: format!("unsupported session bundle schema {}", self.schema_version),
            });
        }
        SessionId::new(self.session_id.clone()).map_err(|error| SessionError::InvalidInput {
            reason: format!("invalid session bundle id: {error}"),
        })?;
        if !strictly_sorted_unique(&self.skills) || !strictly_sorted_unique(&self.mcp_servers) {
            return Err(SessionError::InvalidInput {
                reason: "session bundle skills and MCP servers must be sorted and unique"
                    .to_string(),
            });
        }
        for (index, schema) in self.tool_schemas.iter().enumerate() {
            if !schema.is_object() {
                return Err(SessionError::InvalidInput {
                    reason: format!("tool schema at index {index} is not an object"),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionBundleEnvelope {
    pub bundle: SessionBundleV1,
    pub checksum_sha256: String,
}

impl SessionBundleEnvelope {
    pub fn seal(mut bundle: SessionBundleV1) -> Result<Self, SessionError> {
        bundle.normalize();
        bundle.validate()?;
        let checksum_sha256 = bundle_checksum(&bundle)?;
        Ok(Self {
            bundle,
            checksum_sha256,
        })
    }

    pub fn verify(&self) -> Result<(), SessionError> {
        self.bundle.validate()?;
        let expected = bundle_checksum(&self.bundle)?;
        if expected != self.checksum_sha256 {
            return Err(SessionError::InvalidInput {
                reason: "session bundle checksum mismatch".to_string(),
            });
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, SessionError> {
        self.verify()?;
        serde_json::to_string_pretty(self).map_err(|error| SessionError::InvalidInput {
            reason: format!("serialize session bundle failed: {error}"),
        })
    }

    pub fn from_json(source: &str) -> Result<Self, SessionError> {
        let envelope: Self =
            serde_json::from_str(source).map_err(|error| SessionError::InvalidInput {
                reason: format!("parse session bundle failed: {error}"),
            })?;
        envelope.verify()?;
        Ok(envelope)
    }

    pub fn write_to(&self, path: impl AsRef<Path>) -> Result<PathBuf, SessionError> {
        let path = path.as_ref().to_path_buf();
        // A user-exported portable bundle must remain readable on another installation.
        crate::atomic_write_bytes(&path, self.to_json()?.as_bytes())?;
        Ok(path)
    }

    pub fn read_from(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        let bytes = std::fs::read(path.as_ref())
            .map_err(|error| SessionError::io("read session bundle failed", error))?;
        let source = String::from_utf8(
            crate::private_storage::open(path.as_ref(), &bytes)
                .map_err(|error| SessionError::io("decrypt session bundle failed", error))?,
        )
        .map_err(|error| SessionError::InvalidInput {
            reason: error.to_string(),
        })?;
        Self::from_json(&source)
    }
}

/// 原子化导入便携式会话后生成的具体路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSessionBundle {
    pub session_dir: PathBuf,
    pub transcript_path: PathBuf,
    pub bundle_path: PathBuf,
    pub metadata_path: PathBuf,
}

/// 将项目便携包元数据投影为规范文件存储元数据记录。
/// 所有前端都使用此投影，因此时间戳、标题和工作区恢复语义一致。
pub fn metadata_from_bundle(
    envelope: &SessionBundleEnvelope,
) -> Result<SessionMetadata, SessionError> {
    envelope.verify()?;
    let session_id = SessionId::new(envelope.bundle.session_id.clone()).map_err(|error| {
        SessionError::InvalidInput {
            reason: format!("invalid session id: {error}"),
        }
    })?;
    let metadata = &envelope.bundle.metadata;
    let timestamp = |key: &str| {
        metadata
            .get(key)
            .and_then(Value::as_str)
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map(|value| value.timestamp().max(0) as u64)
    };
    let created_at = timestamp("createdAt").unwrap_or_else(current_unix_seconds);
    let updated_at = timestamp("updatedAt").unwrap_or(created_at);
    let message_count = envelope
        .bundle
        .transcript
        .restored_messages()
        .map_or(0, |messages| messages.len());
    Ok(SessionMetadata {
        session_id,
        created_at,
        updated_at,
        message_count,
        title: metadata
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string),
        tool_call_count: metadata
            .get("toolCallCount")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        total_tokens: metadata
            .get("totalTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        legacy_pid: None,
        legacy_cwd: metadata
            .get("workingDirectory")
            .and_then(Value::as_str)
            .map(PathBuf::from),
        legacy_kind: None,
        legacy_entrypoint: None,
        legacy_started_at: None,
        legacy_extra: metadata.as_object().cloned().unwrap_or_default(),
    })
}

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 原子化地用已验证的便携包替换一个规范的文件存储会话。
///
/// 所有投影都在同级暂存目录下构建并重新读取。
/// 之后才将现有会话目录移开，并将暂存目录重命名到目标位置。
/// 如果交换失败，则恢复之前的会话。
pub fn import_bundle_atomically(
    root: impl AsRef<Path>,
    envelope: &SessionBundleEnvelope,
    metadata: &SessionMetadata,
) -> Result<ImportedSessionBundle, SessionError> {
    prepare_bundle_import(root, envelope, metadata)?.commit()
}

/// Validated private staging data. Dropping before commit leaves live sessions untouched.
pub struct PreparedSessionBundle {
    root: PathBuf,
    staging_root: PathBuf,
    backup_dir: PathBuf,
    session_id: SessionId,
    names: Vec<String>,
    replace_children: bool,
    keep_recovery: bool,
}
impl Drop for PreparedSessionBundle {
    fn drop(&mut self) {
        if !self.keep_recovery && self.staging_root.starts_with(&self.root) {
            let _ = std::fs::remove_dir_all(&self.staging_root);
        }
    }
}

pub fn prepare_bundle_import(
    root: impl AsRef<Path>,
    envelope: &SessionBundleEnvelope,
    metadata: &SessionMetadata,
) -> Result<PreparedSessionBundle, SessionError> {
    envelope.verify()?;
    let session_id = SessionId::new(envelope.bundle.session_id.clone()).map_err(|error| {
        SessionError::InvalidInput {
            reason: format!("invalid imported session id: {error}"),
        }
    })?;
    if metadata.session_id != session_id {
        return Err(SessionError::InvalidInput {
            reason: format!(
                "import metadata session id {} does not match bundle {}",
                metadata.session_id.as_str(),
                session_id.as_str()
            ),
        });
    }

    let root = root.as_ref();
    std::fs::create_dir_all(root)
        .map_err(|error| SessionError::io("create session import root failed", error))?;
    let generation = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging_root = root.join(format!(
        ".{}.import-{}-{generation}",
        session_id.as_str(),
        std::process::id()
    ));
    let backup_dir = root.join(format!(
        ".{}.backup-{}-{generation}",
        session_id.as_str(),
        std::process::id()
    ));
    let staged_store = FileSessionStore::new(&staging_root);
    let staged_dir = staging_root.join(session_id.as_str());

    let build_result = (|| {
        // Staging is private import data; a deleted ID remains hidden until commit.
        crate::SessionEventLog::new(staged_store.event_log_path(&session_id))
            .append_transcript(&envelope.bundle.transcript)?;
        atomic_write_text(
            staged_store.transcript_path(&session_id),
            &envelope.bundle.transcript.encode_text(),
        )?;
        // The internal sidecar contains the same private messages as the transcript.
        atomic_write_text(staged_dir.join("bundle.v1.json"), &envelope.to_json()?)?;
        let metadata_json =
            serde_json::to_string_pretty(metadata).map_err(|error| SessionError::InvalidInput {
                reason: format!("serialize imported session metadata failed: {error}"),
            })?;
        atomic_write_text(staged_store.metadata_path(&session_id), &metadata_json)?;

        if let Some(archive) = envelope.bundle.metadata.get("poemAgentArchive") {
            crate::agent_archive::stage_agent_archive(&staging_root, session_id.as_str(), archive)
                .map_err(|reason| SessionError::InvalidInput { reason })?;
        }
        let restored = crate::SessionEventLog::new(staged_store.event_log_path(&session_id))
            .latest_transcript()?
            .ok_or_else(|| SessionError::InvalidInput {
                reason: "missing staged transcript".into(),
            })?;
        if restored != envelope.bundle.transcript {
            return Err(SessionError::InvalidInput {
                reason: "staged session transcript verification mismatch".to_string(),
            });
        }
        SessionBundleEnvelope::read_from(staged_dir.join("bundle.v1.json"))?.verify()?;
        let restored_metadata = staged_store.load_metadata(&session_id)?;
        if restored_metadata.session_id != session_id {
            return Err(SessionError::InvalidInput {
                reason: "staged session metadata verification mismatch".to_string(),
            });
        }
        Ok(())
    })();
    if let Err(error) = build_result {
        let _ = std::fs::remove_dir_all(&staging_root);
        return Err(error);
    }

    let mut prepared = PreparedSessionBundle {
        root: root.to_path_buf(),
        staging_root,
        backup_dir,
        session_id,
        names: Vec::new(),
        replace_children: envelope.bundle.metadata.get("poemAgentArchive").is_some(),
        keep_recovery: false,
    };
    prepared.names = std::fs::read_dir(&prepared.staging_root)
        .map_err(|e| SessionError::io("read prepared session", e))?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| SessionError::io("read prepared child", e))?;
    prepared.names.sort_by(|a, b| {
        (a != prepared.session_id.as_str())
            .cmp(&(b != prepared.session_id.as_str()))
            .then_with(|| a.cmp(b))
    });
    prepared.validate_targets()?;
    Ok(prepared)
}

impl PreparedSessionBundle {
    fn validate_targets(&self) -> Result<(), SessionError> {
        if self.replace_children {
            crate::agent_archive::owned_child_names(&self.root, self.session_id.as_str())
                .map_err(|reason| SessionError::InvalidInput { reason })?;
        }
        for name in &self.names {
            for existing in std::fs::read_dir(&self.root)
                .map_err(|e| SessionError::io("read import target", e))?
            {
                let existing = existing
                    .map_err(|e| SessionError::io("read import target name", e))?
                    .file_name()
                    .to_string_lossy()
                    .into_owned();
                if existing != *name && existing.to_lowercase() == name.to_lowercase() {
                    return Err(SessionError::InvalidInput {
                        reason: "case-ambiguous existing session directory".into(),
                    });
                }
            }
            let path = self.root.join(name);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(SessionError::InvalidInput {
                    reason: "import refuses a symbolic link target".into(),
                });
            }
            if name != self.session_id.as_str() {
                crate::agent_archive::verify_child_import_target(&path, self.session_id.as_str())
                    .map_err(|reason| SessionError::InvalidInput { reason })?;
            }
        }
        Ok(())
    }
    pub fn commit(mut self) -> Result<ImportedSessionBundle, SessionError> {
        let _storage = poem_config::cache_migration::storage_io_guard()
            .map_err(|reason| SessionError::InvalidInput { reason })?;
        self.validate_targets()?;
        let mut names = self.names.clone();
        let mut obsolete = Vec::new();
        if self.replace_children {
            for name in
                crate::agent_archive::owned_child_names(&self.root, self.session_id.as_str())
                    .map_err(|reason| SessionError::InvalidInput { reason })?
            {
                if !names
                    .iter()
                    .any(|n| n.to_lowercase() == name.to_lowercase())
                {
                    obsolete.push(name.clone());
                    names.push(name);
                }
            }
        }
        let mut moved = Vec::new();
        let commit = (|| -> Result<(), SessionError> {
            for name in &names {
                let target = self.root.join(name);
                let old = target.exists();
                if old {
                    std::fs::create_dir_all(&self.backup_dir)
                        .map_err(|e| SessionError::io("create import backup", e))?;
                    std::fs::rename(&target, self.backup_dir.join(name))
                        .map_err(|e| SessionError::io("backup imported session", e))?;
                }
                let install = !obsolete.contains(name);
                moved.push((name.clone(), old, install));
                if install {
                    std::fs::rename(self.staging_root.join(name), &target)
                        .map_err(|e| SessionError::io("commit prepared session", e))?;
                }
            }
            crate::root_registry::restore_deleted(self.session_id.as_str())
                .map_err(|reason| SessionError::InvalidInput { reason })?;
            Ok(())
        })();
        if let Err(error) = commit {
            let mut rollback = Vec::new();
            for (name, old, installed) in moved.iter().rev() {
                let target = self.root.join(name);
                if *installed && target.exists() {
                    if let Err(e) = std::fs::rename(&target, self.staging_root.join(name)) {
                        rollback.push(e.to_string());
                    }
                }
                if *old {
                    if let Err(e) = std::fs::rename(self.backup_dir.join(name), &target) {
                        rollback.push(e.to_string());
                    }
                }
            }
            self.keep_recovery = true;
            return Err(SessionError::InvalidInput {
                reason: format!(
                    "{error}; recovery at {} / {}; rollback errors: {rollback:?}",
                    self.staging_root.display(),
                    self.backup_dir.display()
                ),
            });
        }
        let target = self.root.join(self.session_id.as_str());
        Ok(ImportedSessionBundle {
            session_dir: target.clone(),
            transcript_path: target.join("transcript.poemai.txt"),
            bundle_path: target.join("bundle.v1.json"),
            metadata_path: target.join("metadata.json"),
        })
    }
}

fn bundle_checksum(bundle: &SessionBundleV1) -> Result<String, SessionError> {
    let bytes = serde_json::to_vec(bundle).map_err(|error| SessionError::InvalidInput {
        reason: format!("serialize session bundle checksum material failed: {error}"),
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn strictly_sorted_unique(values: &[String]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionStore;
    use crate::TranscriptEntry;
    use serde_json::json;

    #[test]
    fn session_bundle_round_trips_complete_context() {
        let session_id = SessionId::new("bundle-round-trip").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "hello".to_string(),
            }],
        };
        let mut bundle = SessionBundleV1::new(&session_id, transcript.clone());
        bundle.system_prompt = Some("system".to_string());
        bundle.tool_schemas = vec![json!({"name":"Read","inputSchema":{"type":"object"}})];
        bundle.skills = vec!["review".to_string(), "review".to_string()];
        bundle.mcp_servers = vec!["local".to_string()];
        bundle.metadata = json!({"permissionMode":"plan","traceId":"trace-1"});

        let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
        let restored = SessionBundleEnvelope::from_json(&envelope.to_json().unwrap()).unwrap();
        assert_eq!(restored.bundle.transcript, transcript);
        assert_eq!(restored.bundle.system_prompt.as_deref(), Some("system"));
        assert_eq!(restored.bundle.skills, ["review"]);
        assert_eq!(restored.bundle.metadata["traceId"], "trace-1");
    }

    #[test]
    fn session_bundle_tampering_fails_closed() {
        let session_id = SessionId::new("bundle-tamper").unwrap();
        let mut envelope =
            SessionBundleEnvelope::seal(SessionBundleV1::new(&session_id, Transcript::default()))
                .unwrap();
        envelope.bundle.system_prompt = Some("tampered".to_string());
        assert!(envelope.verify().is_err());
    }

    #[test]
    fn atomic_import_replaces_complete_session_without_staging_residue() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new("bundle-atomic-import").unwrap();
        let store = FileSessionStore::new(root.path());
        let old = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "old".to_string(),
            }],
        };
        store.save_transcript(&session_id, &old).unwrap();
        std::fs::write(
            root.path().join(session_id.as_str()).join("old-only.txt"),
            "old",
        )
        .unwrap();

        let replacement = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "replacement".to_string(),
            }],
        };
        let envelope =
            SessionBundleEnvelope::seal(SessionBundleV1::new(&session_id, replacement.clone()))
                .unwrap();
        let mut metadata = SessionMetadata::new(session_id.clone());
        metadata.title = Some("Imported".to_string());
        metadata.message_count = 1;

        let imported = import_bundle_atomically(root.path(), &envelope, &metadata).unwrap();

        assert_eq!(store.load_transcript(&session_id).unwrap(), replacement);
        assert_eq!(
            SessionBundleEnvelope::read_from(&imported.bundle_path).unwrap(),
            envelope
        );
        assert_eq!(
            store.load_metadata(&session_id).unwrap().title,
            metadata.title
        );
        assert!(!imported.session_dir.join("old-only.txt").exists());
        let residue = std::fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.contains(".import-") || name.contains(".backup-"))
            .collect::<Vec<_>>();
        assert_eq!(
            residue.len(),
            1,
            "replacement backup must remain recoverable: {residue:?}"
        );
        assert!(residue[0].contains(".backup-"));
        assert_eq!(
            std::fs::read_to_string(
                root.path()
                    .join(&residue[0])
                    .join(session_id.as_str())
                    .join("old-only.txt")
            )
            .unwrap(),
            "old"
        );
    }

    #[test]
    fn bundle_metadata_projection_preserves_canonical_fields() {
        let session_id = SessionId::new("bundle-metadata").unwrap();
        let mut bundle = SessionBundleV1::new(&session_id, Transcript::default());
        bundle.metadata = json!({
            "title": "Imported title",
            "createdAt": "2026-08-01T01:02:03Z",
            "updatedAt": "2026-08-02T03:04:05Z",
            "workingDirectory": "D:/workspace",
            "toolCallCount": 7,
            "totalTokens": 1234,
            "trace": {"traceId": "trace-1"}
        });
        let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
        let metadata = metadata_from_bundle(&envelope).unwrap();
        assert_eq!(metadata.session_id, session_id);
        assert_eq!(metadata.title.as_deref(), Some("Imported title"));
        assert_eq!(metadata.legacy_cwd, Some(PathBuf::from("D:/workspace")));
        assert_eq!(metadata.tool_call_count, 7);
        assert_eq!(metadata.total_tokens, 1234);
        assert_eq!(metadata.legacy_extra["trace"]["traceId"], "trace-1");
        assert!(metadata.updated_at > metadata.created_at);
    }
}
