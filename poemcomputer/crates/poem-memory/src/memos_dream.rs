//! Local, auditable implementation of the MemOS Dream pipeline.
//!
//! The default pipeline is deliberately deterministic. It never claims that a
//! model was used: model-backed summaries can only be supplied through
//! [`DreamInference`].
//!
//! The active server path currently uses its HTTP Dream implementation; this
//! local pipeline remains available for deterministic/offline callers.

use crate::{MemoryEntry, MemoryError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const STATE_VERSION: u32 = 1;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn invalid(reason: impl Into<String>) -> MemoryError {
    MemoryError::InvalidInput {
        reason: reason.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamStatus {
    Pending,
    Running,
    Completed,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamRecordKind {
    Diary,
    Summary,
    Enrichment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamProvenance {
    Heuristic,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamSignal {
    pub signal_id: String,
    pub memory_fingerprints: Vec<String>,
    pub motive: String,
    pub created_at_ms: u64,
    pub status: DreamStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamContext {
    pub context_id: String,
    pub memory_fingerprints: Vec<String>,
    pub sources: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamRecord {
    pub record_id: String,
    pub run_id: String,
    pub kind: DreamRecordKind,
    pub status: DreamStatus,
    pub provenance: DreamProvenance,
    pub source_fingerprints: Vec<String>,
    pub content: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamRun {
    pub run_id: String,
    pub signal_id: String,
    pub status: DreamStatus,
    pub record_ids: Vec<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamInferenceOutput {
    pub summary: String,
    pub enrichment: String,
}

/// Optional model boundary. Implementations must return actual model output;
/// the local pipeline never fabricates a model response.
pub trait DreamInference: Send + Sync {
    fn infer(
        &self,
        context: &DreamContext,
        memories: &[MemoryEntry],
    ) -> Result<DreamInferenceOutput, MemoryError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DreamState {
    version: u32,
    signals: BTreeMap<String, DreamSignal>,
    contexts: BTreeMap<String, DreamContext>,
    records: BTreeMap<String, DreamRecord>,
    runs: BTreeMap<String, DreamRun>,
    idempotency: BTreeMap<String, String>,
}

impl Default for DreamState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            signals: BTreeMap::new(),
            contexts: BTreeMap::new(),
            records: BTreeMap::new(),
            runs: BTreeMap::new(),
            idempotency: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DreamStore {
    path: Option<PathBuf>,
    state: DreamState,
}

impl DreamStore {
    pub fn in_memory() -> Self {
        Self {
            path: None,
            state: DreamState::default(),
        }
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, MemoryError> {
        let path = path.as_ref().to_path_buf();
        let state = if path.exists() {
            let text = fs::read_to_string(&path).map_err(|source| MemoryError::Io {
                context: format!("read Dream state {}", path.display()),
                source,
            })?;
            serde_json::from_str(&text)
                .map_err(|error| invalid(format!("invalid Dream JSON: {error}")))?
        } else {
            DreamState::default()
        };
        if state.version != STATE_VERSION {
            return Err(invalid(format!(
                "unsupported Dream state version {}",
                state.version
            )));
        }
        Ok(Self {
            path: Some(path),
            state,
        })
    }

    pub fn save(&self) -> Result<(), MemoryError> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| invalid("in-memory Dream store has no path"))?;
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(parent) = parent {
            fs::create_dir_all(parent).map_err(|source| MemoryError::Io {
                context: format!("create Dream directory {}", parent.display()),
                source,
            })?;
        }
        // A unique sibling avoids collisions between concurrent writers and
        // allows atomic replacement on Windows as well as Unix.
        let tmp = path.with_file_name(format!(
            ".{}.{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("dream"),
            uuid::Uuid::new_v4().simple()
        ));
        let text = serde_json::to_vec_pretty(&self.state)
            .map_err(|error| invalid(format!("serialize Dream JSON: {error}")))?;
        fs::write(&tmp, text).map_err(|source| MemoryError::Io {
            context: format!("write Dream state {}", tmp.display()),
            source,
        })?;
        fs::rename(&tmp, path).map_err(|source| MemoryError::Io {
            context: format!("replace Dream state {}", path.display()),
            source,
        })?;
        if let Some(parent) = parent {
            if let Ok(directory) = fs::File::open(parent) {
                let _ = directory.sync_all();
            }
        }
        Ok(())
    }

    pub fn records(&self) -> Vec<DreamRecord> {
        self.state.records.values().cloned().collect()
    }
    pub fn runs(&self) -> Vec<DreamRun> {
        self.state.runs.values().cloned().collect()
    }
}

pub struct DreamPipeline<'a> {
    store: &'a mut DreamStore,
    inference: Option<&'a dyn DreamInference>,
}

impl<'a> DreamPipeline<'a> {
    pub fn new(store: &'a mut DreamStore) -> Self {
        Self {
            store,
            inference: None,
        }
    }

    pub fn with_inference(mut self, inference: &'a dyn DreamInference) -> Self {
        self.inference = Some(inference);
        self
    }

    pub fn run(&mut self, memories: &[MemoryEntry]) -> Result<DreamRun, MemoryError> {
        if memories.is_empty() {
            return Err(invalid(
                "Dream requires at least one authorized MemoryEntry",
            ));
        }
        let mut fingerprints: Vec<_> = memories.iter().map(|m| m.fingerprint.clone()).collect();
        fingerprints.sort();
        fingerprints.dedup();
        // Length-prefix each fingerprint so arbitrary imported fingerprints
        // cannot make distinct memory sets share the same idempotency key.
        let idempotency_key = fingerprints
            .iter()
            .map(|fingerprint| format!("{}:{fingerprint}", fingerprint.len()))
            .collect::<String>();
        if let Some(run_id) = self.store.state.idempotency.get(&idempotency_key) {
            return self
                .store
                .state
                .runs
                .get(run_id)
                .cloned()
                .ok_or_else(|| invalid("Dream idempotency index is corrupt"));
        }

        let timestamp = now_ms();
        let run_id = format!("dream_run_{timestamp}_{}", short_key(&idempotency_key));
        let signal_id = format!("dream_signal_{}", short_key(&idempotency_key));
        let context_id = format!("dream_context_{}", short_key(&idempotency_key));
        let signal = DreamSignal {
            signal_id: signal_id.clone(),
            memory_fingerprints: fingerprints.clone(),
            motive: "newness".into(),
            created_at_ms: timestamp,
            status: DreamStatus::Completed,
        };
        let context = DreamContext {
            context_id: context_id.clone(),
            memory_fingerprints: fingerprints.clone(),
            sources: memories
                .iter()
                .map(|m| m.source.display().to_string())
                .collect(),
            tags: memories
                .iter()
                .flat_map(|m| m.tags.iter().cloned())
                .collect(),
        };
        // Do not publish a partial run before inference and record creation
        // succeed. In particular, a transient model failure must not leave a
        // completed-looking signal/context that a retry can mistake for work.
        let deterministic = || {
            (
                format!(
                    "Observed {} authorized memory entr{}.",
                    fingerprints.len(),
                    if fingerprints.len() == 1 { "y" } else { "ies" }
                ),
                format!(
                    "sources={}, tags={}",
                    context.sources.len(),
                    context.tags.len()
                ),
                DreamProvenance::Heuristic,
            )
        };
        let (summary, enrichment, provenance) = if let Some(inference) = self.inference {
            match inference.infer(&context, memories) {
                Ok(output)
                    if !output.summary.trim().is_empty()
                        && !output.enrichment.trim().is_empty() =>
                {
                    (output.summary, output.enrichment, DreamProvenance::Model)
                }
                Ok(_) | Err(_) => deterministic(),
            }
        } else {
            deterministic()
        };
        let entries = [
            (DreamRecordKind::Summary, summary),
            (DreamRecordKind::Enrichment, enrichment),
            (
                DreamRecordKind::Diary,
                format!(
                    "Dream newness run for {} memory entr{}.",
                    fingerprints.len(),
                    if fingerprints.len() == 1 { "y" } else { "ies" }
                ),
            ),
        ];
        let mut record_ids = Vec::new();
        let mut records = Vec::new();
        for (kind, content) in entries {
            let record_id = format!("dream_record_{}_{}", run_id, kind_name(kind));
            records.push((
                record_id.clone(),
                DreamRecord {
                    record_id: record_id.clone(),
                    run_id: run_id.clone(),
                    kind,
                    status: DreamStatus::Completed,
                    provenance,
                    source_fingerprints: fingerprints.clone(),
                    content,
                    created_at_ms: timestamp,
                },
            ));
            record_ids.push(record_id);
        }
        let run = DreamRun {
            run_id: run_id.clone(),
            signal_id: signal_id.clone(),
            status: DreamStatus::Completed,
            record_ids,
            created_at_ms: timestamp,
        };
        let previous_state = self.store.state.clone();
        self.store.state.signals.insert(signal_id.clone(), signal);
        self.store.state.contexts.insert(context_id, context);
        self.store.state.records.extend(records);
        self.store.state.runs.insert(run_id.clone(), run.clone());
        self.store.state.idempotency.insert(idempotency_key, run_id);
        if let Err(error) = self.store.save_if_configured() {
            self.store.state = previous_state;
            return Err(error);
        }
        Ok(run)
    }

    pub fn maintain(&mut self, max_age_ms: u64, now: u64) -> Result<usize, MemoryError> {
        let previous_state = self.store.state.clone();
        let mut changed = 0;
        for record in self.store.state.records.values_mut() {
            if record.status == DreamStatus::Completed
                && now.saturating_sub(record.created_at_ms) > max_age_ms
            {
                record.status = DreamStatus::Skipped;
                changed += 1;
            }
        }
        if let Err(error) = self.store.save_if_configured() {
            self.store.state = previous_state;
            return Err(error);
        }
        Ok(changed)
    }
}

impl DreamStore {
    fn save_if_configured(&self) -> Result<(), MemoryError> {
        if self.path.is_some() {
            self.save()
        } else {
            Ok(())
        }
    }
}

fn short_key(value: &str) -> String {
    format!("{:016x}", stable_hash(value))
}
fn stable_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}
fn kind_name(kind: DreamRecordKind) -> &'static str {
    match kind {
        DreamRecordKind::Diary => "diary",
        DreamRecordKind::Summary => "summary",
        DreamRecordKind::Enrichment => "enrichment",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn default_pipeline_is_auditable_and_idempotent() {
        let entry = MemoryEntry::new("/notes/a.md", "Rust memory")
            .unwrap()
            .with_tags(vec!["rust".into()]);
        let mut store = DreamStore::in_memory();
        let first = DreamPipeline::new(&mut store)
            .run(&[entry.clone()])
            .unwrap();
        let second = DreamPipeline::new(&mut store).run(&[entry]).unwrap();
        assert_eq!(first, second);
        assert_eq!(store.records().len(), 3);
        assert!(
            store
                .records()
                .iter()
                .all(|record| record.provenance == DreamProvenance::Heuristic)
        );
    }

    #[test]
    fn json_persistence_round_trips() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("dream.json");
        let entry = MemoryEntry::new("/notes/a.md", "persist me").unwrap();
        let mut store = DreamStore::open(&path).unwrap();
        DreamPipeline::new(&mut store).run(&[entry]).unwrap();
        let restored = DreamStore::open(&path).unwrap();
        assert_eq!(restored.runs().len(), 1);
        assert_eq!(restored.records().len(), 3);
    }

    #[test]
    fn idempotency_key_distinguishes_delimiter_collisions() {
        let mut first = MemoryEntry::new("/notes/a.md", "first").unwrap();
        first.fingerprint = "a|b".into();
        let mut second = MemoryEntry::new("/notes/b.md", "second").unwrap();
        second.fingerprint = "c".into();
        let mut third = MemoryEntry::new("/notes/c.md", "third").unwrap();
        third.fingerprint = "a".into();
        let mut fourth = MemoryEntry::new("/notes/d.md", "fourth").unwrap();
        fourth.fingerprint = "b|c".into();

        let mut store = DreamStore::in_memory();
        let first_run = DreamPipeline::new(&mut store)
            .run(&[first.clone(), second.clone()])
            .unwrap();
        let distinct_run = DreamPipeline::new(&mut store)
            .run(&[third.clone(), fourth])
            .unwrap();
        let first_retry = DreamPipeline::new(&mut store)
            .run(&[first, second])
            .unwrap();

        assert_ne!(first_run.run_id, distinct_run.run_id);
        assert_eq!(first_run.run_id, first_retry.run_id);
        assert_eq!(store.runs().len(), 2);
        assert_eq!(store.records().len(), 6);
    }

    #[test]
    fn maintenance_is_explicit_and_persisted() {
        let mut store = DreamStore::in_memory();
        let entry = MemoryEntry::new("/notes/a.md", "old").unwrap();
        DreamPipeline::new(&mut store).run(&[entry]).unwrap();
        let changed = DreamPipeline::new(&mut store)
            .maintain(0, u64::MAX)
            .unwrap();
        assert_eq!(changed, 3);
        assert!(
            store
                .records()
                .iter()
                .all(|record| record.status == DreamStatus::Skipped)
        );
    }
}
