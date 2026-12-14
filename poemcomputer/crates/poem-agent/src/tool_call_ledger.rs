use poem_i18n::t_with_params;
use poem_protocol::{ToolUse, ToolUseId};
use poem_session::atomic_write_text;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use thiserror::Error;

const SNAPSHOT_VERSION: u32 = 1;

fn canonical_json(value: &serde_json::Value) -> String {
    fn canonicalize(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.iter().map(canonicalize).collect())
            }
            serde_json::Value::Object(object) => {
                let mut keys = object.keys().collect::<Vec<_>>();
                keys.sort_unstable();
                let mut canonical = serde_json::Map::new();
                for key in keys {
                    canonical.insert(key.clone(), canonicalize(&object[key]));
                }
                serde_json::Value::Object(canonical)
            }
            value => value.clone(),
        }
    }

    serde_json::to_string(&canonicalize(value)).expect("JSON value serialization cannot fail")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub enum ToolCallState {
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub enum DuplicateOperationBehavior {
    ReuseOutcome,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolOperationClaim {
    pub key: String,
    pub behavior: DuplicateOperationBehavior,
}

impl ToolOperationClaim {
    pub fn from_input_json(
        tool_name: &str,
        input_json: &str,
        behavior: DuplicateOperationBehavior,
    ) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(input_json)?;
        Ok(Self::from_value(tool_name, &value, behavior))
    }

    pub fn from_value(
        tool_name: &str,
        value: &serde_json::Value,
        behavior: DuplicateOperationBehavior,
    ) -> Self {
        let canonical = canonical_json(value);
        let material = format!("poem-tool-operation-v1\n{}\n{}", tool_name, canonical);
        Self {
            key: format!("blake3:{}", blake3::hash(material.as_bytes()).to_hex()),
            behavior,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolCallOutcome {
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCallStart {
    Execute { attempt: u32 },
    Reuse(ToolCallOutcome),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ToolCallLedgerError {
    #[error("[0xP000C151] tool call ledger lock is poisoned")]
    Poisoned,
    #[error("[0xP000C152] tool call {tool_use_id} changed its name or input")]
    ConflictingDefinition { tool_use_id: String },
    #[error("[0xP000C153] tool call {tool_use_id} is already running")]
    AlreadyRunning { tool_use_id: String },
    #[error("[0xP000C154] tool call {tool_use_id} is not registered")]
    UnknownToolCall { tool_use_id: String },
    #[error("[0xP000C155] tool call {tool_use_id} cannot finish from state {state:?}")]
    InvalidTransition {
        tool_use_id: String,
        state: ToolCallState,
    },
    #[error("[0xP000C156] failed to load or persist tool call ledger: {reason}")]
    Persistence { reason: String },
    #[error("[0xP000C157] unsupported tool call ledger snapshot version {version}")]
    UnsupportedSnapshotVersion { version: u32 },
}

impl ToolCallLedgerError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-agent tool call ledger 子范围 0xP000C151–0xP000C157。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Poisoned => "0xP000C151",
            Self::ConflictingDefinition { .. } => "0xP000C152",
            Self::AlreadyRunning { .. } => "0xP000C153",
            Self::UnknownToolCall { .. } => "0xP000C154",
            Self::InvalidTransition { .. } => "0xP000C155",
            Self::Persistence { .. } => "0xP000C156",
            Self::UnsupportedSnapshotVersion { .. } => "0xP000C157",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolCallRecord {
    name: String,
    input_json: String,
    state: ToolCallState,
    attempt: u32,
    outcome: Option<ToolCallOutcome>,
    #[serde(default)]
    operation_claim: Option<ToolOperationClaim>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolCallLedgerSnapshot {
    version: u32,
    records: HashMap<ToolUseId, ToolCallRecord>,
}

#[derive(Debug)]
pub struct ToolCallLedger {
    records: Mutex<HashMap<ToolUseId, ToolCallRecord>>,
    persistence_path: Option<PathBuf>,
}

impl Default for ToolCallLedger {
    fn default() -> Self {
        Self {
            records: Mutex::new(HashMap::new()),
            persistence_path: None,
        }
    }
}

impl ToolCallLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_or_new(path: impl Into<PathBuf>) -> Result<Self, ToolCallLedgerError> {
        let persistence_path = path.into();
        let mut records = if persistence_path.exists() {
            let raw = fs::read_to_string(&persistence_path).map_err(|error| {
                ToolCallLedgerError::Persistence {
                    reason: format!("read {}: {error}", persistence_path.display()),
                }
            })?;
            let snapshot: ToolCallLedgerSnapshot =
                serde_json::from_str(&raw).map_err(|error| ToolCallLedgerError::Persistence {
                    reason: format!("decode {}: {error}", persistence_path.display()),
                })?;
            if snapshot.version != SNAPSHOT_VERSION {
                return Err(ToolCallLedgerError::UnsupportedSnapshotVersion {
                    version: snapshot.version,
                });
            }
            snapshot.records
        } else {
            HashMap::new()
        };

        let mut recovered_interruption = false;
        for record in records.values_mut() {
            if record.state == ToolCallState::Running {
                record.state = ToolCallState::Interrupted;
                record.outcome = Some(ToolCallOutcome {
                    content: t_with_params("agent.toolCallInterrupted", &[]),
                    is_error: true,
                });
                recovered_interruption = true;
            }
        }

        let ledger = Self {
            records: Mutex::new(records),
            persistence_path: Some(persistence_path),
        };
        if recovered_interruption {
            ledger.persist()?;
        }
        Ok(ledger)
    }

    pub fn begin_execution(
        &self,
        tool_use: &ToolUse,
    ) -> Result<ToolCallStart, ToolCallLedgerError> {
        self.begin_execution_with_operation(tool_use, None)
    }

    pub fn begin_execution_with_operation(
        &self,
        tool_use: &ToolUse,
        operation_claim: Option<ToolOperationClaim>,
    ) -> Result<ToolCallStart, ToolCallLedgerError> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| ToolCallLedgerError::Poisoned)?;

        if let Some(record) = records.get_mut(&tool_use.id) {
            if record.name != tool_use.name || record.input_json != tool_use.input_json {
                return Err(ToolCallLedgerError::ConflictingDefinition {
                    tool_use_id: tool_use.id.as_str().to_string(),
                });
            }

            return match record.state {
                ToolCallState::Running => Err(ToolCallLedgerError::AlreadyRunning {
                    tool_use_id: tool_use.id.as_str().to_string(),
                }),
                ToolCallState::Completed
                | ToolCallState::Failed
                | ToolCallState::Cancelled
                | ToolCallState::TimedOut
                | ToolCallState::Interrupted => {
                    let outcome = record.outcome.clone().ok_or_else(|| {
                        ToolCallLedgerError::InvalidTransition {
                            tool_use_id: tool_use.id.as_str().to_string(),
                            state: record.state,
                        }
                    })?;
                    Ok(ToolCallStart::Reuse(outcome))
                }
            };
        }

        if let Some(claim) = operation_claim.as_ref() {
            let duplicate = records.iter().find_map(|(tool_use_id, record)| {
                record
                    .operation_claim
                    .as_ref()
                    .filter(|existing| existing.key == claim.key)
                    .map(|_| (tool_use_id.clone(), record.state, record.outcome.clone()))
            });
            if let Some((original_tool_use_id, original_state, original_outcome)) = duplicate {
                let outcome = match (claim.behavior, original_state) {
                    (DuplicateOperationBehavior::ReuseOutcome, ToolCallState::Running) => {
                        ToolCallOutcome {
                            content: format!(
                                "Equivalent side-effecting operation is already running as tool call {}; duplicate execution was suppressed.",
                                original_tool_use_id.as_str()
                            ),
                            is_error: true,
                        }
                    }
                    (DuplicateOperationBehavior::ReuseOutcome, _) => {
                        original_outcome.ok_or_else(|| ToolCallLedgerError::InvalidTransition {
                            tool_use_id: original_tool_use_id.as_str().to_string(),
                            state: original_state,
                        })?
                    }
                    (DuplicateOperationBehavior::Reject, _) => ToolCallOutcome {
                        content: format!(
                            "Equivalent non-idempotent operation was already admitted as tool call {} with state {:?}; duplicate execution was rejected. Provide a distinct explicit idempotency_key only when repetition is intentional.",
                            original_tool_use_id.as_str(),
                            original_state
                        ),
                        is_error: true,
                    },
                };
                records.insert(
                    tool_use.id.clone(),
                    ToolCallRecord {
                        name: tool_use.name.clone(),
                        input_json: tool_use.input_json.clone(),
                        state: if outcome.is_error {
                            ToolCallState::Failed
                        } else {
                            ToolCallState::Completed
                        },
                        attempt: 0,
                        outcome: Some(outcome.clone()),
                        operation_claim: None,
                    },
                );
                if let Err(error) = self.persist_records(&records) {
                    records.remove(&tool_use.id);
                    return Err(error);
                }
                return Ok(ToolCallStart::Reuse(outcome));
            }
        }

        records.insert(
            tool_use.id.clone(),
            ToolCallRecord {
                name: tool_use.name.clone(),
                input_json: tool_use.input_json.clone(),
                state: ToolCallState::Running,
                attempt: 1,
                outcome: None,
                operation_claim,
            },
        );
        if let Err(error) = self.persist_records(&records) {
            records.remove(&tool_use.id);
            return Err(error);
        }
        Ok(ToolCallStart::Execute { attempt: 1 })
    }

    pub fn finish(
        &self,
        tool_use_id: &ToolUseId,
        outcome: ToolCallOutcome,
    ) -> Result<(), ToolCallLedgerError> {
        let terminal_state = if outcome.is_error {
            ToolCallState::Failed
        } else {
            ToolCallState::Completed
        };
        self.finish_with_state(tool_use_id, outcome, terminal_state)
    }

    pub fn cancel(
        &self,
        tool_use_id: &ToolUseId,
        outcome: ToolCallOutcome,
    ) -> Result<(), ToolCallLedgerError> {
        self.finish_with_state(tool_use_id, outcome, ToolCallState::Cancelled)
    }

    pub fn timeout(
        &self,
        tool_use_id: &ToolUseId,
        outcome: ToolCallOutcome,
    ) -> Result<(), ToolCallLedgerError> {
        self.finish_with_state(tool_use_id, outcome, ToolCallState::TimedOut)
    }

    fn finish_with_state(
        &self,
        tool_use_id: &ToolUseId,
        outcome: ToolCallOutcome,
        terminal_state: ToolCallState,
    ) -> Result<(), ToolCallLedgerError> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| ToolCallLedgerError::Poisoned)?;
        let original = {
            let record = records.get_mut(tool_use_id).ok_or_else(|| {
                ToolCallLedgerError::UnknownToolCall {
                    tool_use_id: tool_use_id.as_str().to_string(),
                }
            })?;

            if record.state != ToolCallState::Running {
                return Err(ToolCallLedgerError::InvalidTransition {
                    tool_use_id: tool_use_id.as_str().to_string(),
                    state: record.state,
                });
            }

            let original = record.clone();
            record.state = terminal_state;
            record.outcome = Some(outcome);
            original
        };
        if let Err(error) = self.persist_records(&records) {
            records.insert(tool_use_id.clone(), original);
            return Err(error);
        }
        Ok(())
    }

    pub fn state(
        &self,
        tool_use_id: &ToolUseId,
    ) -> Result<Option<ToolCallState>, ToolCallLedgerError> {
        let records = self
            .records
            .lock()
            .map_err(|_| ToolCallLedgerError::Poisoned)?;
        Ok(records.get(tool_use_id).map(|record| record.state))
    }

    pub fn attempt(&self, tool_use_id: &ToolUseId) -> Result<Option<u32>, ToolCallLedgerError> {
        let records = self
            .records
            .lock()
            .map_err(|_| ToolCallLedgerError::Poisoned)?;
        Ok(records.get(tool_use_id).map(|record| record.attempt))
    }

    pub fn persistence_path(&self) -> Option<&Path> {
        self.persistence_path.as_deref()
    }

    fn persist(&self) -> Result<(), ToolCallLedgerError> {
        let records = self
            .records
            .lock()
            .map_err(|_| ToolCallLedgerError::Poisoned)?;
        self.persist_records(&records)
    }

    fn persist_records(
        &self,
        records: &HashMap<ToolUseId, ToolCallRecord>,
    ) -> Result<(), ToolCallLedgerError> {
        let Some(path) = &self.persistence_path else {
            return Ok(());
        };
        let snapshot = ToolCallLedgerSnapshot {
            version: SNAPSHOT_VERSION,
            records: records.clone(),
        };
        let payload =
            serde_json::to_string(&snapshot).map_err(|error| ToolCallLedgerError::Persistence {
                reason: format!("encode {}: {error}", path.display()),
            })?;
        atomic_write_text(path, &payload).map_err(|error| ToolCallLedgerError::Persistence {
            reason: format!("write {}: {error}", path.display()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "poem-agent-ledger-{name}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn tool_use_with_id(id: &str, input_json: &str) -> ToolUse {
        ToolUse {
            id: ToolUseId::new(id).unwrap(),
            name: "Echo".to_string(),
            input_json: input_json.to_string(),
        }
    }

    fn tool_use(input_json: &str) -> ToolUse {
        tool_use_with_id("toolu_ledger", input_json)
    }

    fn operation_claim(
        input_json: &str,
        behavior: DuplicateOperationBehavior,
    ) -> ToolOperationClaim {
        ToolOperationClaim::from_input_json("Echo", input_json, behavior).unwrap()
    }

    #[test]
    fn operation_claim_canonicalizes_recursive_object_key_order() {
        let first = operation_claim(
            r#"{"path":"a","metadata":{"z":2,"a":1},"content":"x"}"#,
            DuplicateOperationBehavior::ReuseOutcome,
        );
        let reordered = operation_claim(
            r#"{"content":"x","metadata":{"a":1,"z":2},"path":"a"}"#,
            DuplicateOperationBehavior::ReuseOutcome,
        );

        assert_eq!(first.key, reordered.key);
    }

    #[test]
    fn reuses_equivalent_operation_outcome_across_distinct_tool_use_ids() {
        let ledger = ToolCallLedger::new();
        let original = tool_use_with_id("toolu_original", r#"{"path":"a","content":"x"}"#);
        let duplicate = tool_use_with_id("toolu_duplicate", r#"{"content":"x","path":"a"}"#);
        let claim = operation_claim(
            &original.input_json,
            DuplicateOperationBehavior::ReuseOutcome,
        );

        assert_eq!(
            ledger
                .begin_execution_with_operation(&original, Some(claim.clone()))
                .unwrap(),
            ToolCallStart::Execute { attempt: 1 }
        );
        let outcome = ToolCallOutcome {
            content: "written once".to_string(),
            is_error: false,
        };
        ledger.finish(&original.id, outcome.clone()).unwrap();

        assert_eq!(
            ledger
                .begin_execution_with_operation(&duplicate, Some(claim))
                .unwrap(),
            ToolCallStart::Reuse(outcome)
        );
        assert_eq!(ledger.attempt(&duplicate.id).unwrap(), Some(0));
        assert_eq!(
            ledger.state(&duplicate.id).unwrap(),
            Some(ToolCallState::Completed)
        );
    }

    #[test]
    fn rejects_equivalent_non_idempotent_operation_across_distinct_ids() {
        let ledger = ToolCallLedger::new();
        let original = tool_use_with_id("toolu_shell_original", r#"{"command":"echo once"}"#);
        let duplicate = tool_use_with_id("toolu_shell_duplicate", r#"{"command":"echo once"}"#);
        let claim = operation_claim(&original.input_json, DuplicateOperationBehavior::Reject);

        ledger
            .begin_execution_with_operation(&original, Some(claim.clone()))
            .unwrap();
        ledger
            .finish(
                &original.id,
                ToolCallOutcome {
                    content: "once".to_string(),
                    is_error: false,
                },
            )
            .unwrap();

        let ToolCallStart::Reuse(outcome) = ledger
            .begin_execution_with_operation(&duplicate, Some(claim))
            .unwrap()
        else {
            panic!("duplicate non-idempotent operation must not execute");
        };
        assert!(outcome.is_error);
        assert!(outcome.content.contains("idempotency_key"));
        assert_eq!(ledger.attempt(&duplicate.id).unwrap(), Some(0));
        assert_eq!(
            ledger.state(&duplicate.id).unwrap(),
            Some(ToolCallState::Failed)
        );
    }

    #[test]
    fn suppresses_equivalent_operation_while_original_is_running() {
        let ledger = ToolCallLedger::new();
        let original = tool_use_with_id("toolu_running_original", r#"{"path":"a"}"#);
        let duplicate = tool_use_with_id("toolu_running_duplicate", r#"{"path":"a"}"#);
        let claim = operation_claim(
            &original.input_json,
            DuplicateOperationBehavior::ReuseOutcome,
        );

        ledger
            .begin_execution_with_operation(&original, Some(claim.clone()))
            .unwrap();
        let ToolCallStart::Reuse(outcome) = ledger
            .begin_execution_with_operation(&duplicate, Some(claim))
            .unwrap()
        else {
            panic!("running equivalent operation must be suppressed");
        };
        assert!(outcome.is_error);
        assert!(outcome.content.contains("already running"));
        assert_eq!(ledger.attempt(&duplicate.id).unwrap(), Some(0));
    }

    #[test]
    fn reload_preserves_operation_claim_for_cross_id_reuse() {
        let root = temp_root("operation-reload");
        let path = root.join("ledger.json");
        let original = tool_use_with_id("toolu_persisted_original", r#"{"path":"a"}"#);
        let duplicate = tool_use_with_id("toolu_persisted_duplicate", r#"{"path":"a"}"#);
        let claim = operation_claim(
            &original.input_json,
            DuplicateOperationBehavior::ReuseOutcome,
        );
        let outcome = ToolCallOutcome {
            content: "persisted write".to_string(),
            is_error: false,
        };

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger
            .begin_execution_with_operation(&original, Some(claim.clone()))
            .unwrap();
        ledger.finish(&original.id, outcome.clone()).unwrap();
        drop(ledger);

        let recovered = ToolCallLedger::load_or_new(&path).unwrap();
        assert_eq!(
            recovered
                .begin_execution_with_operation(&duplicate, Some(claim))
                .unwrap(),
            ToolCallStart::Reuse(outcome)
        );
        assert_eq!(recovered.attempt(&duplicate.id).unwrap(), Some(0));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loads_snapshot_without_operation_claim_field() {
        let root = temp_root("legacy-snapshot");
        let path = root.join("ledger.json");
        std::fs::create_dir_all(&root).unwrap();
        let snapshot = serde_json::json!({
            "version": 1,
            "records": {
                "toolu_legacy": {
                    "name": "Echo",
                    "inputJson": r#"{"value":"once"}"#,
                    "state": "Completed",
                    "attempt": 1,
                    "outcome": {"content": "legacy", "isError": false}
                }
            }
        });
        std::fs::write(&path, serde_json::to_string(&snapshot).unwrap()).unwrap();

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        let legacy = tool_use_with_id("toolu_legacy", r#"{"value":"once"}"#);
        assert_eq!(
            ledger.begin_execution(&legacy).unwrap(),
            ToolCallStart::Reuse(ToolCallOutcome {
                content: "legacy".to_string(),
                is_error: false,
            })
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reuses_terminal_outcome_without_starting_another_attempt() {
        let ledger = ToolCallLedger::new();
        let tool_use = tool_use(r#"{"value":"once"}"#);

        assert_eq!(
            ledger.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Execute { attempt: 1 }
        );
        ledger
            .finish(
                &tool_use.id,
                ToolCallOutcome {
                    content: "done".to_string(),
                    is_error: false,
                },
            )
            .unwrap();

        assert_eq!(
            ledger.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Reuse(ToolCallOutcome {
                content: "done".to_string(),
                is_error: false,
            })
        );
        assert_eq!(ledger.attempt(&tool_use.id).unwrap(), Some(1));
    }

    #[test]
    fn rejects_reused_id_with_conflicting_input() {
        let ledger = ToolCallLedger::new();
        let original = tool_use(r#"{"value":"one"}"#);
        let conflicting = tool_use(r#"{"value":"two"}"#);

        ledger.begin_execution(&original).unwrap();

        assert_eq!(
            ledger.begin_execution(&conflicting).unwrap_err(),
            ToolCallLedgerError::ConflictingDefinition {
                tool_use_id: "toolu_ledger".to_string(),
            }
        );
    }

    #[test]
    fn recovers_running_call_as_interrupted_without_reexecuting() {
        let root = temp_root("recovery");
        let path = root.join("ledger.json");
        let tool_use = tool_use(r#"{"value":"once"}"#);

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger.begin_execution(&tool_use).unwrap();
        drop(ledger);

        let recovered = ToolCallLedger::load_or_new(&path).unwrap();
        assert_eq!(
            recovered.state(&tool_use.id).unwrap(),
            Some(ToolCallState::Interrupted)
        );
        assert!(matches!(
            recovered.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Reuse(ToolCallOutcome { is_error: true, .. })
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_corrupt_snapshot() {
        let root = temp_root("corrupt");
        let path = root.join("ledger.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&path, "{not-json").unwrap();

        assert!(matches!(
            ToolCallLedger::load_or_new(&path).unwrap_err(),
            ToolCallLedgerError::Persistence { .. }
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_unsupported_snapshot_version() {
        let root = temp_root("unsupported-version");
        let path = root.join("ledger.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&path, r#"{"version":2,"records":{}}"#).unwrap();

        assert_eq!(
            ToolCallLedger::load_or_new(&path).unwrap_err(),
            ToolCallLedgerError::UnsupportedSnapshotVersion { version: 2 }
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reloads_completed_outcome_without_reexecution() {
        let root = temp_root("completed");
        let path = root.join("ledger.json");
        let tool_use = tool_use(r#"{"value":"once"}"#);

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger.begin_execution(&tool_use).unwrap();
        ledger
            .finish(
                &tool_use.id,
                ToolCallOutcome {
                    content: "persisted result".to_string(),
                    is_error: false,
                },
            )
            .unwrap();
        drop(ledger);

        let recovered = ToolCallLedger::load_or_new(&path).unwrap();
        assert_eq!(
            recovered.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Reuse(ToolCallOutcome {
                content: "persisted result".to_string(),
                is_error: false,
            })
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn persists_cancelled_outcome_and_reuses_it_without_reexecution() {
        let root = temp_root("cancelled");
        let path = root.join("ledger.json");
        let tool_use = tool_use(r#"{"value":"once"}"#);
        let outcome = ToolCallOutcome {
            content: "cancelled by user".to_string(),
            is_error: true,
        };

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger.begin_execution(&tool_use).unwrap();
        ledger.cancel(&tool_use.id, outcome.clone()).unwrap();
        assert_eq!(
            ledger.state(&tool_use.id).unwrap(),
            Some(ToolCallState::Cancelled)
        );
        drop(ledger);

        let recovered = ToolCallLedger::load_or_new(&path).unwrap();
        assert_eq!(
            recovered.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Reuse(outcome)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn persists_timed_out_outcome_and_reuses_it_without_reexecution() {
        let root = temp_root("timed-out");
        let path = root.join("ledger.json");
        let tool_use = tool_use(r#"{"value":"once"}"#);
        let outcome = ToolCallOutcome {
            content: "tool execution timed out".to_string(),
            is_error: true,
        };

        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger.begin_execution(&tool_use).unwrap();
        ledger.timeout(&tool_use.id, outcome.clone()).unwrap();
        assert_eq!(
            ledger.state(&tool_use.id).unwrap(),
            Some(ToolCallState::TimedOut)
        );
        drop(ledger);

        let recovered = ToolCallLedger::load_or_new(&path).unwrap();
        assert_eq!(
            recovered.begin_execution(&tool_use).unwrap(),
            ToolCallStart::Reuse(outcome)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rolls_back_begin_when_snapshot_persistence_fails() {
        let root = temp_root("write-failure");
        std::fs::write(&root, "parent-is-a-file").unwrap();
        let ledger = ToolCallLedger::load_or_new(root.join("ledger.json")).unwrap();
        let tool_use = tool_use(r#"{"value":"once"}"#);

        assert!(matches!(
            ledger.begin_execution(&tool_use).unwrap_err(),
            ToolCallLedgerError::Persistence { .. }
        ));
        assert_eq!(ledger.state(&tool_use.id).unwrap(), None);

        let _ = std::fs::remove_file(root);
    }

    #[test]
    fn rolls_back_duplicate_record_when_snapshot_persistence_fails() {
        let root = temp_root("duplicate-write-failure");
        let path = root.join("ledger.json");
        let original = tool_use_with_id("toolu_rollback_original", r#"{"path":"a"}"#);
        let duplicate = tool_use_with_id("toolu_rollback_duplicate", r#"{"path":"a"}"#);
        let claim = operation_claim(
            &original.input_json,
            DuplicateOperationBehavior::ReuseOutcome,
        );
        let ledger = ToolCallLedger::load_or_new(&path).unwrap();
        ledger
            .begin_execution_with_operation(&original, Some(claim.clone()))
            .unwrap();
        ledger
            .finish(
                &original.id,
                ToolCallOutcome {
                    content: "persisted".to_string(),
                    is_error: false,
                },
            )
            .unwrap();

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&root).unwrap();
        std::fs::write(&root, "parent-is-a-file").unwrap();

        assert!(matches!(
            ledger
                .begin_execution_with_operation(&duplicate, Some(claim))
                .unwrap_err(),
            ToolCallLedgerError::Persistence { .. }
        ));
        assert_eq!(ledger.state(&duplicate.id).unwrap(), None);
        assert_eq!(
            ledger.state(&original.id).unwrap(),
            Some(ToolCallState::Completed)
        );

        let _ = std::fs::remove_file(root);
    }
}
