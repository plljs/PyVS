//! Local MemOS configuration facade.
//!
//! This module owns configuration state only. Durable users, cubes, memories,
//! and scheduler tasks remain the responsibility of existing runtimes.

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{error::Error, fmt};

pub const MOS_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MosMode {
    Native,
    Memos,
}

impl MosMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Memos => "memos",
        }
    }
}

impl fmt::Display for MosMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl TryFrom<&str> for MosMode {
    type Error = MosConfigError;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "native" => Ok(Self::Native),
            "memos" => Ok(Self::Memos),
            other => Err(MosConfigError::InvalidMode(other.to_owned())),
        }
    }
}

impl Serialize for MosMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MosMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_from(value.as_str()).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosIdentity {
    workspace_id: String,
    cube_id: String,
}

impl MosIdentity {
    pub fn new(
        workspace_id: impl Into<String>,
        cube_id: impl Into<String>,
    ) -> Result<Self, MosConfigError> {
        let identity = Self {
            workspace_id: workspace_id.into(),
            cube_id: cube_id.into(),
        };
        identity.validate()?;
        Ok(identity)
    }
    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }
    pub fn cube_id(&self) -> &str {
        &self.cube_id
    }
    fn validate(&self) -> Result<(), MosConfigError> {
        validate_identity_part("workspace_id", &self.workspace_id)?;
        validate_identity_part("cube_id", &self.cube_id)
    }
}

impl Serialize for MosIdentity {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        (&self.workspace_id, &self.cube_id).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MosIdentity {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let (workspace_id, cube_id) = <(String, String)>::deserialize(deserializer)?;
        Self::new(workspace_id, cube_id).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosConfig {
    version: u32,
    mode: MosMode,
    identity: MosIdentity,
    scheduler_enabled: bool,
}

impl MosConfig {
    pub fn new(
        mode: MosMode,
        workspace_id: impl Into<String>,
        cube_id: impl Into<String>,
        scheduler_enabled: bool,
    ) -> Result<Self, MosConfigError> {
        let config = Self {
            version: MOS_CONFIG_VERSION,
            mode,
            identity: MosIdentity::new(workspace_id, cube_id)?,
            scheduler_enabled,
        };
        config.validate()?;
        Ok(config)
    }
    pub fn version(&self) -> u32 {
        self.version
    }
    pub fn mode(&self) -> MosMode {
        self.mode
    }
    pub fn identity(&self) -> &MosIdentity {
        &self.identity
    }
    pub fn scheduler_enabled(&self) -> bool {
        self.scheduler_enabled
    }
    pub fn validate(&self) -> Result<(), MosConfigError> {
        if self.version != MOS_CONFIG_VERSION {
            return Err(MosConfigError::UnsupportedVersion(self.version));
        }
        self.identity.validate()
    }
    pub fn to_json(&self) -> Result<String, MosConfigError> {
        self.validate()?;
        serde_json::to_string(self).map_err(MosConfigError::Serialization)
    }
    pub fn to_json_pretty(&self) -> Result<String, MosConfigError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(MosConfigError::Serialization)
    }
    pub fn from_json(value: &str) -> Result<Self, MosConfigError> {
        serde_json::from_str(value).map_err(MosConfigError::Serialization)
    }
}

impl Serialize for MosConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        struct Wire<'a> {
            version: u32,
            mode: MosMode,
            workspace_id: &'a str,
            cube_id: &'a str,
            scheduler_enabled: bool,
        }
        Wire {
            version: self.version,
            mode: self.mode,
            workspace_id: self.identity.workspace_id(),
            cube_id: self.identity.cube_id(),
            scheduler_enabled: self.scheduler_enabled,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MosConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            version: u32,
            mode: MosMode,
            workspace_id: String,
            cube_id: String,
            scheduler_enabled: bool,
        }
        let wire = Wire::deserialize(deserializer)?;
        if wire.version != MOS_CONFIG_VERSION {
            return Err(serde::de::Error::custom(
                MosConfigError::UnsupportedVersion(wire.version),
            ));
        }
        MosConfig::new(
            wire.mode,
            wire.workspace_id,
            wire.cube_id,
            wire.scheduler_enabled,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosFacade {
    config: MosConfig,
}

impl MosFacade {
    pub fn new(config: MosConfig) -> Result<Self, MosConfigError> {
        config.validate()?;
        Ok(Self { config })
    }
    pub fn from_parts(
        mode: MosMode,
        workspace_id: impl Into<String>,
        cube_id: impl Into<String>,
        scheduler_enabled: bool,
    ) -> Result<Self, MosConfigError> {
        Self::new(MosConfig::new(
            mode,
            workspace_id,
            cube_id,
            scheduler_enabled,
        )?)
    }
    /// Build the facade from the same runtime context used by the SQLite
    /// memory paths. This keeps the MOS identity from drifting away from the
    /// native/MemOS storage namespace when callers switch modes.
    pub fn from_cli_context(
        context: &crate::CliContext,
        session: &poem_protocol::SessionId,
    ) -> Result<Self, crate::CliError> {
        let mode = crate::memory::memory_mode(context)?;
        let mode = MosMode::try_from(mode).map_err(|error| crate::CliError::InvalidInput {
            reason: error.to_string(),
        })?;
        let access = crate::memory::memory_access_context(context, session);
        let scheduler_enabled = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryScheduler")
            .map(|value| {
                poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
                    .map(|settings| settings.enabled)
                    .map_err(|reason| crate::CliError::Config { reason })
            })
            .transpose()?
            .unwrap_or(false);
        let workspace_id = access.workspace_id;
        Self::from_parts(mode, workspace_id.clone(), workspace_id, scheduler_enabled).map_err(
            |error| crate::CliError::Config {
                reason: error.to_string(),
            },
        )
    }
    pub fn config(&self) -> &MosConfig {
        &self.config
    }
    pub fn mode(&self) -> MosMode {
        self.config.mode()
    }
    pub fn identity(&self) -> &MosIdentity {
        self.config.identity()
    }
    pub fn scheduler_enabled(&self) -> bool {
        self.config.scheduler_enabled()
    }
    pub fn set_mode(&mut self, mode: MosMode) {
        self.config.mode = mode;
    }
    pub fn set_identity(
        &mut self,
        workspace_id: impl Into<String>,
        cube_id: impl Into<String>,
    ) -> Result<(), MosConfigError> {
        self.config.identity = MosIdentity::new(workspace_id, cube_id)?;
        Ok(())
    }
    pub fn set_scheduler_enabled(&mut self, enabled: bool) {
        self.config.scheduler_enabled = enabled;
    }
    pub fn to_json(&self) -> Result<String, MosConfigError> {
        self.config.to_json()
    }
    pub fn from_json(value: &str) -> Result<Self, MosConfigError> {
        Self::new(MosConfig::from_json(value)?)
    }
}

#[derive(Debug)]
pub enum MosConfigError {
    InvalidMode(String),
    InvalidIdentity { field: &'static str, reason: String },
    UnsupportedVersion(u32),
    Serialization(serde_json::Error),
}

impl fmt::Display for MosConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMode(mode) => write!(
                formatter,
                "{}",
                t_with_params("cli.memosOs.unsupportedMode", &[("mode", mode.as_str())])
            ),
            Self::InvalidIdentity { field, reason } => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.invalidIdentity",
                    &[("field", *field), ("reason", reason.as_str())]
                )
            ),
            Self::UnsupportedVersion(version) => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.unsupportedConfigVersion",
                    &[("version", version.to_string().as_str())]
                )
            ),
            Self::Serialization(error) => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.invalidConfigJson",
                    &[("error", error.to_string().as_str())]
                )
            ),
        }
    }
}

impl Error for MosConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Serialization(error) => Some(error),
            _ => None,
        }
    }
}

/// Version of the local MOS protocol slice. This does not imply a remote API.
pub const MOS_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MosMemoryBatchRequest {
    pub version: u32,
    pub workspace_id: String,
    pub cube_id: String,
    #[serde(default)]
    pub entries: Vec<poem_db::MemoryEntry>,
}

impl MosMemoryBatchRequest {
    pub fn new(
        workspace_id: impl Into<String>,
        cube_id: impl Into<String>,
        entries: Vec<poem_db::MemoryEntry>,
    ) -> Result<Self, MosProtocolError> {
        let request = Self {
            version: MOS_PROTOCOL_VERSION,
            workspace_id: workspace_id.into(),
            cube_id: cube_id.into(),
            entries,
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), MosProtocolError> {
        if self.version != MOS_PROTOCOL_VERSION {
            return Err(MosProtocolError::UnsupportedVersion(self.version));
        }
        validate_identity_part("workspace_id", &self.workspace_id)
            .map_err(MosProtocolError::InvalidIdentity)?;
        validate_identity_part("cube_id", &self.cube_id)
            .map_err(MosProtocolError::InvalidIdentity)?;
        for entry in &self.entries {
            if entry.workspace_id != self.workspace_id {
                return Err(MosProtocolError::NamespaceMismatch {
                    entry_id: entry.id.clone(),
                    expected: self.workspace_id.clone(),
                    actual: entry.workspace_id.clone(),
                });
            }
            if entry
                .metadata
                .get("mem_cube_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|cube| cube != self.cube_id)
            {
                return Err(MosProtocolError::CubeMismatch {
                    entry_id: entry.id.clone(),
                    expected: self.cube_id.clone(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MosMemoryBatchResponse {
    pub version: u32,
    pub workspace_id: String,
    pub cube_id: String,
    pub entries: Vec<poem_db::MemoryEntry>,
}

impl MosMemoryBatchResponse {
    pub fn from_request(request: &MosMemoryBatchRequest) -> Result<Self, MosProtocolError> {
        request.validate()?;
        Ok(Self {
            version: request.version,
            workspace_id: request.workspace_id.clone(),
            cube_id: request.cube_id.clone(),
            entries: request.entries.clone(),
        })
    }
}

#[derive(Debug)]
pub enum MosProtocolError {
    UnsupportedVersion(u32),
    InvalidIdentity(MosConfigError),
    NamespaceMismatch {
        entry_id: String,
        expected: String,
        actual: String,
    },
    CubeMismatch {
        entry_id: String,
        expected: String,
    },
}

impl fmt::Display for MosProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.unsupportedProtocolVersion",
                    &[("version", version.to_string().as_str())]
                )
            ),
            Self::InvalidIdentity(error) => error.fmt(formatter),
            Self::NamespaceMismatch {
                entry_id,
                expected,
                actual,
            } => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.namespaceMismatch",
                    &[
                        ("entry_id", entry_id.as_str()),
                        ("actual", actual.as_str()),
                        ("expected", expected.as_str()),
                    ]
                )
            ),
            Self::CubeMismatch { entry_id, expected } => write!(
                formatter,
                "{}",
                t_with_params(
                    "cli.memosOs.cubeMismatch",
                    &[
                        ("entry_id", entry_id.as_str()),
                        ("expected", expected.as_str())
                    ]
                )
            ),
        }
    }
}

impl Error for MosProtocolError {}

fn validate_identity_part(field: &'static str, value: &str) -> Result<(), MosConfigError> {
    if value.is_empty() {
        return Err(MosConfigError::InvalidIdentity {
            field,
            reason: t("cli.memosOs.identity.empty"),
        });
    }
    if value.len() > 256 {
        return Err(MosConfigError::InvalidIdentity {
            field,
            reason: t("cli.memosOs.identity.tooLong"),
        });
    }
    if value != value.trim() {
        return Err(MosConfigError::InvalidIdentity {
            field,
            reason: t("cli.memosOs.identity.edgeWhitespace"),
        });
    }
    if value.chars().any(|character| {
        character.is_control()
            || character.is_whitespace()
            || matches!(character, '/' | '\\' | '"' | '\0')
    }) {
        return Err(MosConfigError::InvalidIdentity {
            field,
            reason: t("cli.memosOs.identity.forbiddenChars"),
        });
    }
    if matches!(value, "." | "..") {
        return Err(MosConfigError::InvalidIdentity {
            field,
            reason: t("cli.memosOs.identity.traversal"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_is_strict_and_preserves_the_memory_namespace() {
        let unknown = r#"{"version":1,"workspace_id":"workspace","cube_id":"cube","entries":[],"remote":true}"#;
        assert!(serde_json::from_str::<MosMemoryBatchRequest>(unknown).is_err());
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new("mos-protocol-test").unwrap(),
            poem_db::MemoryScope::Workspace,
            "key".into(),
            "value".into(),
        );
        entry.workspace_id = "workspace".into();
        let request = MosMemoryBatchRequest::new("workspace", "cube", vec![entry]).unwrap();
        let restored: MosMemoryBatchRequest =
            serde_json::from_str(&serde_json::to_string(&request).unwrap()).unwrap();
        assert_eq!(restored, request);
        assert_eq!(
            MosMemoryBatchResponse::from_request(&request)
                .unwrap()
                .entries
                .len(),
            1
        );
    }

    #[test]
    fn protocol_rejects_namespace_drift() {
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new("mos-protocol-test").unwrap(),
            poem_db::MemoryScope::Workspace,
            "key".into(),
            "value".into(),
        );
        entry.workspace_id = "other-workspace".into();
        assert!(matches!(
            MosMemoryBatchRequest::new("workspace", "cube", vec![entry]),
            Err(MosProtocolError::NamespaceMismatch { .. })
        ));
    }

    #[test]
    fn protocol_rejects_cube_drift_when_entry_declares_cube() {
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new("mos-protocol-cube").unwrap(),
            poem_db::MemoryScope::Workspace,
            "key".into(),
            "value".into(),
        );
        entry.workspace_id = "workspace".into();
        entry.metadata["mem_cube_id"] = serde_json::json!("other-cube");
        assert!(matches!(
            MosMemoryBatchRequest::new("workspace", "cube", vec![entry]),
            Err(MosProtocolError::CubeMismatch { .. })
        ));
    }

    #[test]
    fn facade_round_trips_a_valid_local_configuration() {
        let facade =
            MosFacade::from_parts(MosMode::Memos, "sha256:abc", "workspace", true).unwrap();
        let restored = MosFacade::from_json(&facade.to_json().unwrap()).unwrap();
        assert_eq!(restored, facade);
        assert_eq!(restored.identity().workspace_id(), "sha256:abc");
        assert_eq!(restored.identity().cube_id(), "workspace");
    }

    #[test]
    fn updates_validate_before_replacing_identity() {
        let mut facade =
            MosFacade::from_parts(MosMode::Native, "workspace", "cube", false).unwrap();
        assert!(facade.set_identity("workspace", "bad/cube").is_err());
        assert_eq!(facade.identity().cube_id(), "cube");
    }

    #[test]
    fn mode_and_scheduler_are_managed_together() {
        let mut facade =
            MosFacade::from_parts(MosMode::Native, "workspace", "cube", false).unwrap();
        facade.set_mode(MosMode::Memos);
        facade.set_scheduler_enabled(true);
        assert_eq!(facade.mode(), MosMode::Memos);
        assert!(facade.scheduler_enabled());
    }

    #[test]
    fn malformed_json_is_rejected_strictly() {
        let unknown = r#"{"version":1,"mode":"memos","workspace_id":"workspace","cube_id":"cube","scheduler_enabled":true,"unexpected":true}"#;
        assert!(MosConfig::from_json(unknown).is_err());
        let invalid_identity = r#"{"version":1,"mode":"memos","workspace_id":"workspace/root","cube_id":"cube","scheduler_enabled":true}"#;
        assert!(MosConfig::from_json(invalid_identity).is_err());
    }

    #[test]
    fn unsupported_versions_and_modes_are_rejected() {
        let version = r#"{"version":2,"mode":"memos","workspace_id":"workspace","cube_id":"cube","scheduler_enabled":true}"#;
        assert!(MosConfig::from_json(version).is_err());
        assert!(MosMode::try_from("remote").is_err());
    }

    #[test]
    fn facade_uses_the_same_runtime_namespace_as_memory_storage() {
        let root = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(root.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled": true}),
        );
        let session = poem_protocol::SessionId::new("mos-facade-test").unwrap();
        let facade = MosFacade::from_cli_context(&context, &session).unwrap();
        assert_eq!(facade.mode(), MosMode::Memos);
        assert!(facade.scheduler_enabled());
        assert_eq!(
            facade.identity().workspace_id(),
            crate::memory::memory_workspace_id(root.path())
        );
        assert_eq!(
            facade.identity().cube_id(),
            facade.identity().workspace_id()
        );
    }
}
