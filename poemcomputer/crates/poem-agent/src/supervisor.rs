use crate::{
    AgentError, AgentId, AgentLifecycleEventPage, AgentMailboxSnapshot, AgentOrchestrator,
    AgentOrchestratorSnapshot, PendingAgentMessageStatus,
};
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

const SUPERVISOR_JOURNAL_VERSION: u32 = 1;

#[path = "supervisor_read_index.rs"]
mod read_index;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SupervisorJournalRecord {
    version: u32,
    sequence: u64,
    event_id: String,
    event_kind: String,
    acknowledged_sequences: BTreeSet<u64>,
    orchestrator: AgentOrchestratorSnapshot,
    checksum: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorCommit {
    pub sequence: u64,
    pub duplicate: bool,
}

#[derive(Debug)]
struct SupervisorState {
    next_sequence: u64,
    applied_event_ids: BTreeSet<String>,
    acknowledged_sequences: BTreeSet<u64>,
    deliverable_sequences: BTreeSet<u64>,
}

#[derive(Debug, Clone)]
pub struct DurableAgentSupervisor {
    journal_path: PathBuf,
    journal_lock: Arc<Mutex<fd_lock::RwLock<File>>>,
    orchestrator: Arc<Mutex<AgentOrchestrator>>,
    state: Arc<Mutex<SupervisorState>>,
    read_index: Arc<Mutex<Option<Arc<read_index::VerifiedSupervisorReadIndex>>>>,
}

impl DurableAgentSupervisor {
    pub fn journal_path(&self) -> &Path {
        &self.journal_path
    }

    /// Serialize the live worker lifecycle for one Agent across processes that share
    /// this supervisor journal. The lock is held only for the duration of `operation`;
    /// OS process exit releases it automatically, allowing recovery to take over.
    pub fn with_agent_worker_lock<T>(
        &self,
        id: &AgentId,
        operation: impl FnOnce() -> T,
    ) -> Result<T, AgentError> {
        let mut lock = self.open_agent_worker_lock(id)?;
        let _guard = lock.write().map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorCrossProcessLockFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        Ok(operation())
    }

    /// Inspect/transition a stopped worker without waiting for an active lifecycle.
    /// In particular, a caller holding session I/O must never block on the worker
    /// that needs the same session I/O guard to finish shutting down.
    pub fn try_with_agent_worker_lock<T>(
        &self,
        id: &AgentId,
        operation: impl FnOnce() -> T,
    ) -> Result<Option<T>, AgentError> {
        let mut lock = self.open_agent_worker_lock(id)?;
        let _guard = match lock.try_write() {
            Ok(guard) => guard,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => {
                return Err(AgentError::ExecutionFailed {
                    reason: t_with_params(
                        "agent.supervisorCrossProcessLockFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
        };
        Ok(Some(operation()))
    }

    fn open_agent_worker_lock(&self, id: &AgentId) -> Result<fd_lock::RwLock<File>, AgentError> {
        let parent = self.journal_path.parent().unwrap_or_else(|| Path::new("."));
        let journal_name = self
            .journal_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("agent-supervisor");
        let lock_dir = parent.join(format!(".{journal_name}.workers"));
        fs::create_dir_all(&lock_dir).map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorLockOpenFailed",
                &[
                    ("path", &lock_dir.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        // AgentId has no length or character restrictions. A fixed-length digest
        // avoids path-component limits and keeps arbitrary IDs out of filesystem paths.
        let id_digest = blake3::hash(id.as_str().as_bytes()).to_hex();
        let lock_path = lock_dir.join(format!("{id_digest}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| AgentError::ExecutionFailed {
                reason: t_with_params(
                    "agent.supervisorLockOpenFailed",
                    &[
                        ("path", &lock_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        Ok(fd_lock::RwLock::new(file))
    }

    pub fn open(path: impl Into<PathBuf>) -> Result<Self, AgentError> {
        let journal_path = path.into();
        if let Some(parent) = journal_path.parent() {
            fs::create_dir_all(parent).map_err(|error| AgentError::ExecutionFailed {
                reason: t_with_params(
                    "agent.supervisorJournalDirCreateFailed",
                    &[
                        ("path", &parent.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        }
        let journal_lock = Arc::new(Mutex::new(open_journal_lock(&journal_path)?));
        let mut read_cache = None;
        let index = with_file_lock(&journal_lock, || {
            read_index::refresh(&journal_path, &mut read_cache)
        })?;
        let recovered = &index.recovered;
        Ok(Self {
            journal_path,
            journal_lock,
            orchestrator: Arc::new(Mutex::new(recovered.orchestrator.clone())),
            state: Arc::new(Mutex::new(SupervisorState {
                next_sequence: recovered.next_sequence,
                applied_event_ids: recovered.applied_event_ids.clone(),
                acknowledged_sequences: recovered.acknowledged_sequences.clone(),
                deliverable_sequences: recovered.deliverable_sequences.clone(),
            })),
            read_index: Arc::new(Mutex::new(read_cache)),
        })
    }

    pub fn orchestrator(&self) -> Arc<Mutex<AgentOrchestrator>> {
        self.orchestrator.clone()
    }

    pub fn snapshot(&self) -> Result<AgentOrchestratorSnapshot, AgentError> {
        self.refresh_from_disk()?;
        Ok(self.lock_orchestrator()?.snapshot())
    }

    /// Recover the original acceptance state for one logical mutation. Full
    /// journal validation prevents using an event from a corrupt/partial history.
    pub fn committed_event_state(
        &self,
        event_id: &str,
    ) -> Result<Option<(String, AgentOrchestratorSnapshot)>, AgentError> {
        with_file_lock(&self.journal_lock, || {
            // Most compatibility probes are for new invocations. The verified
            // index already contains every accepted event ID; an absent ID
            // needs no second deserialization of all full snapshots. Refresh
            // still hashes every current byte and fails on invalid sources.
            if !self
                .refresh_read_index_locked()?
                .recovered
                .applied_event_ids
                .contains(event_id)
            {
                return Ok(None);
            }
            let mut accepted = None;
            self.refresh_from_disk_locked_observing(|record| {
                if record.event_id == event_id {
                    accepted = Some((record.event_kind.clone(), record.orchestrator.clone()));
                }
            })?;
            Ok(accepted)
        })
    }

    /// Read a consistent snapshot and the first journal sequence containing each
    /// recipient/message ID, including retained channel outbox IDs. This order survives wall-clock changes and
    /// recovery without adding fields to existing checksum-protected records.
    pub fn snapshot_with_pending_message_sequences(
        &self,
    ) -> Result<
        (
            AgentOrchestratorSnapshot,
            BTreeMap<AgentId, BTreeMap<String, u64>>,
        ),
        AgentError,
    > {
        self.snapshot_with_channel_history()
            .map(|(snapshot, sequences, _)| (snapshot, sequences))
    }

    /// Read mailbox/outbox and channel archive ordering from one verified journal
    /// replay under one file lock, so merging the two never observes mixed commits.
    pub fn snapshot_with_channel_history(
        &self,
    ) -> Result<
        (
            AgentOrchestratorSnapshot,
            BTreeMap<AgentId, BTreeMap<String, u64>>,
            BTreeMap<String, u64>,
        ),
        AgentError,
    > {
        with_file_lock(&self.journal_lock, || {
            let index = self.refresh_read_index_locked()?;
            Ok((
                index.recovered.orchestrator.snapshot(),
                index.message_sequences.clone(),
                index.archive_sequences.clone(),
            ))
        })
    }

    pub fn event_page(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<AgentLifecycleEventPage, AgentError> {
        self.refresh_from_disk()?;
        self.lock_orchestrator()?.events_after(cursor, limit)
    }

    /// Read one bounded lifecycle-event page filtered to the caller's visible Agent set.
    pub fn event_page_for_agents(
        &self,
        cursor: u64,
        limit: usize,
        visible_agents: &BTreeSet<crate::AgentId>,
    ) -> Result<AgentLifecycleEventPage, AgentError> {
        self.refresh_from_disk()?;
        self.lock_orchestrator()?
            .events_after_for_agents(cursor, limit, visible_agents)
    }

    /// A caller-scoped event page and endpoint visibility from one verified
    /// journal state. Unlike a host-supplied ID set, this cannot combine an old
    /// authorization decision with a later tree or event stream.
    pub fn event_page_for_caller(
        &self,
        cursor: u64,
        limit: usize,
        caller: Option<&crate::AgentId>,
    ) -> Result<(AgentLifecycleEventPage, BTreeSet<crate::AgentId>), AgentError> {
        with_file_lock(&self.journal_lock, || {
            self.refresh_read_index_locked()?
                .recovered
                .orchestrator
                .events_after_for_caller(cursor, limit, caller)
        })
    }

    pub fn mailbox_snapshots(&self) -> Result<Vec<AgentMailboxSnapshot>, AgentError> {
        self.refresh_from_disk()?;
        Ok(self.lock_orchestrator()?.mailbox_snapshots())
    }

    pub fn pending_message_status(
        &self,
        id: &AgentId,
        message_id: &str,
    ) -> Result<Option<PendingAgentMessageStatus>, AgentError> {
        self.refresh_from_disk()?;
        self.lock_orchestrator()?
            .pending_message_status(id, message_id)
    }

    pub fn commit<F>(
        &self,
        event_id: impl Into<String>,
        event_kind: impl Into<String>,
        mutation: F,
    ) -> Result<SupervisorCommit, AgentError>
    where
        F: FnOnce(&mut AgentOrchestrator) -> Result<(), AgentError>,
    {
        self.commit_internal(event_id, event_kind, mutation)
    }

    pub fn transact<F, R>(
        &self,
        event_id: impl Into<String>,
        event_kind: impl Into<String>,
        mutation: F,
    ) -> Result<(SupervisorCommit, R), AgentError>
    where
        F: FnOnce(&mut AgentOrchestrator) -> Result<R, AgentError>,
    {
        let event_id = event_id.into();
        if self.lock_state()?.applied_event_ids.contains(&event_id) {
            return Err(AgentError::InvalidInput {
                reason: t_with_params(
                    "agent.supervisorTransactEventIdNotReplayable",
                    &[("event_id", &event_id)],
                ),
            });
        }
        let mut result = None;
        let commit = self.commit_internal(event_id, event_kind, |orchestrator| {
            result = Some(mutation(orchestrator)?);
            Ok(())
        })?;
        let result = result.ok_or_else(|| AgentError::ExecutionFailed {
            reason: "supervisor transaction completed without producing a result".to_string(),
        })?;
        Ok((commit, result))
    }

    fn commit_internal<F>(
        &self,
        event_id: impl Into<String>,
        event_kind: impl Into<String>,
        mutation: F,
    ) -> Result<SupervisorCommit, AgentError>
    where
        F: FnOnce(&mut AgentOrchestrator) -> Result<(), AgentError>,
    {
        let event_id = event_id.into();
        if event_id.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t_with_params("agent.eventIdCannotBeEmpty", &[]),
            });
        }
        let event_kind = event_kind.into();
        with_file_lock(&self.journal_lock, || {
            self.refresh_from_disk_locked()?;
            let mut state = self.lock_state()?;
            if state.applied_event_ids.contains(&event_id) {
                let sequence =
                    find_event_sequence(&self.journal_path, &event_id)?.ok_or_else(|| {
                        AgentError::ExecutionFailed {
                            reason: t_with_params(
                                "agent.supervisorDedupIndexMissingEvent",
                                &[("event_id", &event_id)],
                            ),
                        }
                    })?;
                return Ok(SupervisorCommit {
                    sequence,
                    duplicate: true,
                });
            }
            let mut orchestrator = self.lock_orchestrator()?;
            let mut next_orchestrator = orchestrator.clone();
            mutation(&mut next_orchestrator)?;
            let sequence = state.next_sequence;
            let previous_legacy = orchestrator
                .channel_archive_posts()
                .iter()
                .filter(|post| post.legacy_source_sequence.is_some())
                .map(|post| (post.post_id.as_str(), post))
                .collect::<BTreeMap<_, _>>();
            for post in next_orchestrator.channel_archive_posts() {
                if (post.legacy_source_sequence.is_some()
                    || previous_legacy.contains_key(post.post_id.as_str()))
                    && (post
                        .legacy_source_sequence
                        .is_some_and(|source| source >= sequence)
                        || previous_legacy.get(post.post_id.as_str()).copied() != Some(post))
                {
                    return Err(AgentError::InvalidInput {
                        reason: "cannot forge or modify recovered legacy channel acceptance".into(),
                    });
                }
            }
            let record = build_record(
                sequence,
                event_id.clone(),
                event_kind,
                state.acknowledged_sequences.clone(),
                next_orchestrator.snapshot(),
            )?;
            append_record(&self.journal_path, &record)?;
            *orchestrator = next_orchestrator;
            state.next_sequence =
                sequence
                    .checked_add(1)
                    .ok_or_else(|| AgentError::ExecutionFailed {
                        reason: t_with_params("agent.sequenceOverflow", &[]),
                    })?;
            state.applied_event_ids.insert(event_id);
            state.deliverable_sequences.insert(sequence);
            Ok(SupervisorCommit {
                sequence,
                duplicate: false,
            })
        })
    }

    pub fn ack(
        &self,
        sequence: u64,
        event_id: impl Into<String>,
    ) -> Result<SupervisorCommit, AgentError> {
        let event_id = event_id.into();
        with_file_lock(&self.journal_lock, || {
            self.refresh_from_disk_locked()?;
            let mut state = self.lock_state()?;
            if sequence == 0 || sequence >= state.next_sequence {
                return Err(AgentError::InvalidInput {
                    reason: t_with_params(
                        "agent.cannotAckUncommittedSequence",
                        &[("sequence", &sequence.to_string())],
                    ),
                });
            }
            if state.applied_event_ids.contains(&event_id) {
                let existing =
                    find_event_sequence(&self.journal_path, &event_id)?.ok_or_else(|| {
                        AgentError::ExecutionFailed {
                            reason: t_with_params(
                                "agent.supervisorAckDedupMissingJournalRecord",
                                &[("event_id", &event_id)],
                            ),
                        }
                    })?;
                return Ok(SupervisorCommit {
                    sequence: existing,
                    duplicate: true,
                });
            }
            let mut next_acknowledged_sequences = state.acknowledged_sequences.clone();
            next_acknowledged_sequences.insert(sequence);
            let journal_sequence = state.next_sequence;
            let orchestrator = self.lock_orchestrator()?;
            let record = build_record(
                journal_sequence,
                event_id.clone(),
                "ack".to_string(),
                next_acknowledged_sequences.clone(),
                orchestrator.snapshot(),
            )?;
            append_record(&self.journal_path, &record)?;
            state.acknowledged_sequences = next_acknowledged_sequences;
            state.next_sequence =
                journal_sequence
                    .checked_add(1)
                    .ok_or_else(|| AgentError::ExecutionFailed {
                        reason: t_with_params("agent.sequenceOverflow", &[]),
                    })?;
            state.applied_event_ids.insert(event_id);
            Ok(SupervisorCommit {
                sequence: journal_sequence,
                duplicate: false,
            })
        })
    }

    pub fn pending_sequences(&self) -> Result<Vec<u64>, AgentError> {
        self.refresh_from_disk()?;
        let state = self.lock_state()?;
        Ok(state
            .deliverable_sequences
            .iter()
            .copied()
            .filter(|sequence| !state.acknowledged_sequences.contains(sequence))
            .collect())
    }

    pub fn next_sequence(&self) -> Result<u64, AgentError> {
        self.refresh_from_disk()?;
        Ok(self.lock_state()?.next_sequence)
    }

    fn refresh_from_disk(&self) -> Result<(), AgentError> {
        with_file_lock(&self.journal_lock, || self.refresh_from_disk_locked())
    }

    fn refresh_from_disk_locked(&self) -> Result<(), AgentError> {
        self.refresh_read_index_locked().map(|_| ())
    }

    fn refresh_read_index_locked(
        &self,
    ) -> Result<Arc<read_index::VerifiedSupervisorReadIndex>, AgentError> {
        // Cache corruption is recoverable: it is never an authorization source.
        // Always recheck journal bytes and rebuild from the journal if necessary.
        let mut cache = match self.read_index.lock() {
            Ok(cache) => cache,
            Err(poisoned) => {
                let mut cache = poisoned.into_inner();
                *cache = None;
                self.read_index.clear_poison();
                cache
            }
        };
        let index = read_index::refresh(&self.journal_path, &mut cache)?;
        drop(cache);
        let recovered = &index.recovered;
        let mut state = self.lock_state()?;
        let mut orchestrator = self.lock_orchestrator()?;
        state.next_sequence = recovered.next_sequence;
        state.applied_event_ids = recovered.applied_event_ids.clone();
        state.acknowledged_sequences = recovered.acknowledged_sequences.clone();
        state.deliverable_sequences = recovered.deliverable_sequences.clone();
        *orchestrator = recovered.orchestrator.clone();
        Ok(index)
    }

    fn refresh_from_disk_locked_observing(
        &self,
        observe: impl FnMut(&SupervisorJournalRecord),
    ) -> Result<(), AgentError> {
        let recovered = recover_journal_observing(&self.journal_path, observe)?;
        let mut state = self.lock_state()?;
        let mut orchestrator = self.lock_orchestrator()?;
        state.next_sequence = recovered.next_sequence;
        state.applied_event_ids = recovered.applied_event_ids;
        state.acknowledged_sequences = recovered.acknowledged_sequences;
        state.deliverable_sequences = recovered.deliverable_sequences;
        *orchestrator = recovered.orchestrator;
        Ok(())
    }

    fn lock_orchestrator(&self) -> Result<MutexGuard<'_, AgentOrchestrator>, AgentError> {
        self.orchestrator
            .lock()
            .map_err(|_| AgentError::ExecutionFailed {
                reason: t_with_params("agent.orchestratorLockPoisoned", &[]),
            })
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, SupervisorState>, AgentError> {
        self.state.lock().map_err(|_| AgentError::ExecutionFailed {
            reason: t_with_params("agent.stateLockPoisoned", &[]),
        })
    }
}

#[derive(Debug)]
struct RecoveredSupervisor {
    orchestrator: AgentOrchestrator,
    next_sequence: u64,
    applied_event_ids: BTreeSet<String>,
    acknowledged_sequences: BTreeSet<u64>,
    deliverable_sequences: BTreeSet<u64>,
}

fn recover_journal_observing(
    path: &Path,
    observe: impl FnMut(&SupervisorJournalRecord),
) -> Result<RecoveredSupervisor, AgentError> {
    if !path.exists() {
        return Ok(RecoveredSupervisor {
            orchestrator: AgentOrchestrator::default(),
            next_sequence: 1,
            applied_event_ids: BTreeSet::new(),
            acknowledged_sequences: BTreeSet::new(),
            deliverable_sequences: BTreeSet::new(),
        });
    }
    let file = File::open(path).map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorJournalReadFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    recover_journal_from_reader(BufReader::new(file), observe)
}

fn recover_journal_from_reader(
    reader: impl BufRead,
    mut observe: impl FnMut(&SupervisorJournalRecord),
) -> Result<RecoveredSupervisor, AgentError> {
    let mut expected_sequence = 1u64;
    let mut applied_event_ids = BTreeSet::new();
    let mut deliverable_sequences = BTreeSet::new();
    let mut last_record = None;
    // Older snapshots stored channel existence only in live subscriptions. Keep
    // verified historical membership in memory after replay, without rewriting
    // any legacy record or its checksum. A later normal commit persists it.
    let mut channel_history = BTreeMap::<String, crate::AgentChannelMetadata>::new();
    let mut legacy_archive =
        crate::channel_archive_recovery::LegacyChannelArchiveRecovery::default();
    for (line_index, line) in reader.lines().enumerate() {
        let line = line.map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorJournalLineReadFailed",
                &[
                    ("line", &(line_index + 1).to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let record: SupervisorJournalRecord =
            serde_json::from_str(&line).map_err(|error| AgentError::ExecutionFailed {
                reason: t_with_params(
                    "agent.supervisorJournalLineCorrupted",
                    &[
                        ("line", &(line_index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        validate_record(&record, expected_sequence, line_index + 1)?;
        for run in &record.orchestrator.runs {
            for topic in run
                .spec
                .subscriptions
                .iter()
                .filter(|topic| crate::orchestrator::valid_registered_channel(topic))
            {
                if run.spec.id.as_str().trim().is_empty() {
                    return Err(AgentError::InvalidInput {
                        reason: "empty Agent id in historical channel membership".into(),
                    });
                }
                channel_history
                    .entry(topic.clone())
                    .or_default()
                    .member_ids
                    .insert(run.spec.id.clone());
            }
        }
        for (topic, metadata) in &record.orchestrator.channel_registry {
            channel_history
                .entry(topic.clone())
                .or_default()
                .member_ids
                .extend(metadata.member_ids.iter().cloned());
        }
        legacy_archive.observe(
            record.sequence,
            &record.event_id,
            &record.event_kind,
            &record.orchestrator,
            &channel_history,
        )?;
        if !applied_event_ids.insert(record.event_id.clone()) {
            return Err(AgentError::ExecutionFailed {
                reason: t_with_params(
                    "agent.supervisorJournalDuplicateEventId",
                    &[("event_id", &record.event_id)],
                ),
            });
        }
        if record.event_kind != "ack" {
            deliverable_sequences.insert(record.sequence);
        }
        expected_sequence =
            expected_sequence
                .checked_add(1)
                .ok_or_else(|| AgentError::ExecutionFailed {
                    reason: t_with_params("agent.recoverySequenceOverflow", &[]),
                })?;
        observe(&record);
        last_record = Some(record);
    }
    let Some(last_record) = last_record else {
        return Ok(RecoveredSupervisor {
            orchestrator: AgentOrchestrator::default(),
            next_sequence: 1,
            applied_event_ids,
            acknowledged_sequences: BTreeSet::new(),
            deliverable_sequences,
        });
    };
    let mut snapshot = last_record.orchestrator;
    for (topic, metadata) in channel_history {
        snapshot
            .channel_registry
            .entry(topic)
            .or_default()
            .member_ids
            .extend(metadata.member_ids);
    }
    legacy_archive.extend_snapshot(&mut snapshot)?;
    Ok(RecoveredSupervisor {
        orchestrator: AgentOrchestrator::from_snapshot(snapshot)?,
        next_sequence: expected_sequence,
        applied_event_ids,
        acknowledged_sequences: last_record.acknowledged_sequences,
        deliverable_sequences,
    })
}

fn open_journal_lock(path: &Path) -> Result<fd_lock::RwLock<File>, AgentError> {
    let lock_path = path.with_extension("lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorLockOpenFailed",
                &[
                    ("path", &lock_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    Ok(fd_lock::RwLock::new(file))
}

fn with_file_lock<T>(
    lock: &Arc<Mutex<fd_lock::RwLock<File>>>,
    operation: impl FnOnce() -> Result<T, AgentError>,
) -> Result<T, AgentError> {
    let mut lock = lock.lock().map_err(|_| AgentError::ExecutionFailed {
        reason: "Agent supervisor file-lock mutex is corrupted".to_string(),
    })?;
    let _guard = lock.write().map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorCrossProcessLockFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    operation()
}

fn build_record(
    sequence: u64,
    event_id: String,
    event_kind: String,
    acknowledged_sequences: BTreeSet<u64>,
    orchestrator: AgentOrchestratorSnapshot,
) -> Result<SupervisorJournalRecord, AgentError> {
    let mut record = SupervisorJournalRecord {
        version: SUPERVISOR_JOURNAL_VERSION,
        sequence,
        event_id,
        event_kind,
        acknowledged_sequences,
        orchestrator,
        checksum: String::new(),
    };
    record.checksum = checksum_for_record(&record)?;
    Ok(record)
}

fn validate_record(
    record: &SupervisorJournalRecord,
    expected_sequence: u64,
    line_number: usize,
) -> Result<(), AgentError> {
    if record.version != SUPERVISOR_JOURNAL_VERSION {
        return Err(AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.journalVersionUnsupported",
                &[("line", &line_number.to_string())],
            ),
        });
    }
    if record.sequence != expected_sequence {
        return Err(AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorJournalSequenceDiscontinuous",
                &[
                    ("expected", &expected_sequence.to_string()),
                    ("actual", &record.sequence.to_string()),
                ],
            ),
        });
    }
    if checksum_for_record(record)? != record.checksum {
        return Err(AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.journalChecksumMismatch",
                &[("line", &line_number.to_string())],
            ),
        });
    }
    Ok(())
}

fn checksum_for_record(record: &SupervisorJournalRecord) -> Result<String, AgentError> {
    let mut unsigned = record.clone();
    unsigned.checksum.clear();
    let bytes = serde_json::to_vec(&unsigned).map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorChecksumSerializeFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

fn append_record(path: &Path, record: &SupervisorJournalRecord) -> Result<(), AgentError> {
    let line = serde_json::to_string(record).map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorJournalSerializeFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorJournalOpenFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    writeln!(file, "{line}").map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorJournalWriteFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    file.sync_data()
        .map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorJournalSyncFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })
}

fn find_event_sequence(path: &Path, event_id: &str) -> Result<Option<u64>, AgentError> {
    if !path.exists() {
        return Ok(None);
    }
    let file = File::open(path).map_err(|error| AgentError::ExecutionFailed {
        reason: t_with_params(
            "agent.supervisorJournalDedupReadFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|error| AgentError::ExecutionFailed {
            reason: t_with_params(
                "agent.supervisorJournalDedupLineReadFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        let record: SupervisorJournalRecord =
            serde_json::from_str(&line).map_err(|error| AgentError::ExecutionFailed {
                reason: t_with_params(
                    "agent.supervisorJournalDedupParseFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        if record.event_id == event_id {
            return Ok(Some(record.sequence));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentId, AgentSpec};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_journal(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poem-agent-supervisor-{name}-{}.jsonl",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ))
    }

    fn spec(id: &str) -> AgentSpec {
        AgentSpec {
            id: AgentId::new(id).expect("valid agent id"),
            role: "reviewer".to_string(),
            prompt: "review".to_string(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        }
    }

    #[test]
    fn journal_sequence_ack_dedupe_and_restart_recovery_are_lossless() {
        let path = temp_journal("recovery");
        let supervisor = DurableAgentSupervisor::open(&path).expect("open supervisor");
        let created = supervisor
            .commit("create-agent-a", "fork", |orchestrator| {
                orchestrator.fork(spec("agent-a"), true)
            })
            .expect("commit create");
        assert_eq!(created.sequence, 1);
        assert!(!created.duplicate);
        let duplicate = supervisor
            .commit("create-agent-a", "fork", |_| {
                panic!("duplicate must not mutate")
            })
            .expect("dedupe create");
        assert_eq!(duplicate.sequence, 1);
        assert!(duplicate.duplicate);
        let started = supervisor
            .commit("start-agent-a", "run", |orchestrator| {
                orchestrator.run(
                    &AgentId::new("agent-a").expect("valid agent id"),
                    false,
                    std::time::Duration::from_secs(1),
                )
            })
            .expect("commit start");
        assert_eq!(started.sequence, 2);
        supervisor.ack(1, "ack-create-agent-a").expect("ack create");
        assert_eq!(supervisor.pending_sequences().expect("pending"), vec![2]);
        drop(supervisor);

        let recovered = DurableAgentSupervisor::open(&path).expect("recover supervisor");
        assert_eq!(recovered.next_sequence().expect("next sequence"), 4);
        assert_eq!(
            recovered
                .pending_sequences()
                .expect("pending after restart"),
            vec![2]
        );
        let snapshot = recovered.snapshot().expect("recovered snapshot");
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.runs[0].status, crate::AgentStatus::Running);
        let duplicate_after_restart = recovered
            .commit("start-agent-a", "run", |_| {
                panic!("restart duplicate must not mutate")
            })
            .expect("dedupe after restart");
        assert_eq!(duplicate_after_restart.sequence, 2);
        assert!(duplicate_after_restart.duplicate);
        let _ = fs::remove_file(path);
    }

    /// 校验和是对「读入后重新序列化」的记录计算的（`checksum_for_record`）。
    ///
    /// 要回答的问题：以后给快照结构体**新增**一个 `#[serde(default)]` 字段，已落盘的旧日志
    /// 还能不能通过校验？这里用两个本地结构体复刻这一情形，结论如下，也是新增字段必须遵守的规则：
    /// - 新字段在默认值时**仍会序列化**：旧记录读入后重新序列化多出一个字段，校验和变化，旧日志被判为损坏。
    /// - 新字段加 `skip_serializing_if`（默认值时不序列化）：重新序列化与原字节一致，旧日志保持有效。
    #[test]
    fn legacy_channel_membership_replays_without_rewriting_old_checksums() {
        let path = temp_journal("legacy-empty-channel");
        let mut old = AgentOrchestrator::new();
        let agent = AgentId::new("legacy-empty-member").unwrap();
        old.fork(spec(agent.as_str()), true).unwrap();
        old.get_run_mut(&agent)
            .unwrap()
            .spec
            .subscriptions
            .push("channel-legacy-empty".into());
        let subscribed = old.snapshot();
        assert!(subscribed.channel_registry.is_empty());
        append_record(
            &path,
            &build_record(
                1,
                "old-subscribe".into(),
                "legacy".into(),
                BTreeSet::new(),
                subscribed,
            )
            .unwrap(),
        )
        .unwrap();
        old.get_run_mut(&agent).unwrap().spec.subscriptions.clear();
        append_record(
            &path,
            &build_record(
                2,
                "old-unsubscribe".into(),
                "legacy".into(),
                BTreeSet::new(),
                old.snapshot(),
            )
            .unwrap(),
        )
        .unwrap();
        let original = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&original).contains("channel_registry"));
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        let snapshot = supervisor.snapshot().unwrap();
        assert_eq!(
            snapshot.channel_registry["channel-legacy-empty"].member_ids,
            std::iter::once(agent).collect()
        );
        assert!(snapshot.runs[0].spec.subscriptions.is_empty());
        assert!(snapshot.channel_archive_posts.is_empty());
        assert_eq!(
            fs::read(&path).unwrap(),
            original,
            "migration is a verified read view, never an old-record rewrite"
        );
        assert_eq!(
            supervisor.snapshot_with_channel_history().unwrap().0,
            snapshot
        );
        supervisor
            .commit("persist-recovered-channel", "test-checkpoint", |_| Ok(()))
            .unwrap();
        assert!(fs::read(&path).unwrap().starts_with(&original));
        assert_eq!(
            DurableAgentSupervisor::open(&path)
                .unwrap()
                .snapshot()
                .unwrap(),
            snapshot
        );
        // An invalid old checksum cannot contribute membership to a successful view.
        let corrupt = String::from_utf8(original).unwrap().replacen(
            "legacy-empty-member",
            "tampered-member",
            1,
        );
        fs::write(&path, corrupt).unwrap();
        assert!(DurableAgentSupervisor::open(&path).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn legacy_channel_registry_fields_and_acceptance_reads_preserve_checksum_validation() {
        let path = temp_journal("channel-metadata-compat");
        let mut snapshot = AgentOrchestrator::new().snapshot();
        let legacy = r#"{"member_ids":[]}"#;
        let metadata: crate::AgentChannelMetadata = serde_json::from_str(legacy).unwrap();
        assert_eq!(serde_json::to_string(&metadata).unwrap(), legacy);
        snapshot
            .channel_registry
            .insert("channel-legacy-metadata".into(), metadata);
        let record = build_record(
            1,
            "legacy-metadata".into(),
            "legacy".into(),
            BTreeSet::new(),
            snapshot.clone(),
        )
        .unwrap();
        append_record(&path, &record).unwrap();
        let original = fs::read(&path).unwrap();
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        assert_eq!(
            supervisor.committed_event_state("legacy-metadata").unwrap(),
            Some(("legacy".into(), snapshot))
        );
        assert!(
            supervisor
                .committed_event_state("absent")
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        supervisor
            .commit("later", "checkpoint", |_| Ok(()))
            .unwrap();
        let corrupt =
            fs::read_to_string(&path)
                .unwrap()
                .replacen("checkpoint", "tampered-checkpoint", 1);
        fs::write(&path, corrupt).unwrap();
        assert!(
            supervisor.committed_event_state("legacy-metadata").is_err(),
            "an earlier valid acceptance must not bypass corruption later in the journal"
        );
        assert!(
            supervisor.committed_event_state("still-absent").is_err(),
            "a missing event is not permission to ignore corrupt source bytes"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn legacy_silent_post_delivery_default_preserves_bytes_and_journal_checksum() {
        let path = temp_journal("legacy-silent-archive");
        let old = format!(
            r#"{{"post_id":"{}","topic":"channel-legacy-archive","sender":null,"content":"[Agent channel #channel-legacy-archive from main]\nold","member_ids":[],"created_at_ms":1}}"#,
            "a".repeat(64)
        );
        let post: crate::AgentChannelArchivePost = serde_json::from_str(&old).unwrap();
        assert!(post.delivery.is_none());
        assert_eq!(serde_json::to_string(&post).unwrap(), old);
        let mut snapshot = AgentOrchestrator::new().snapshot();
        snapshot.channel_registry.insert(
            "channel-legacy-archive".into(),
            crate::AgentChannelMetadata::default(),
        );
        snapshot.channel_archive_posts.push(post);
        let record = build_record(
            1,
            "legacy-silent-post".into(),
            "agent_control_channel_append".into(),
            BTreeSet::new(),
            snapshot.clone(),
        )
        .unwrap();
        append_record(&path, &record).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(
            DurableAgentSupervisor::open(&path)
                .unwrap()
                .snapshot()
                .unwrap(),
            snapshot
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let _ = fs::remove_file(path);
    }

    fn legacy_post_snapshot(author: &str) -> (AgentOrchestratorSnapshot, String) {
        let mut old = AgentOrchestrator::new();
        let topic = "channel-legacy-post";
        for name in ["old-author", "old-reader", "old-other"] {
            let mut item = spec(name);
            item.subscriptions.push(topic.into());
            old.fork(item, true).unwrap();
        }
        let post_id = "c".repeat(64);
        let content = format!("[Agent channel #{topic} from {author}]\noriginal report");
        for name in ["old-reader", "old-other"] {
            let recipient = AgentId::new(name).unwrap();
            old.queue_pending_message_with_id(
                &recipient,
                crate::channel_recipient_message_id(&post_id, &recipient),
                content.clone(),
            )
            .unwrap();
        }
        (old.snapshot(), post_id)
    }

    fn append_legacy_post(path: &Path, snapshot: AgentOrchestratorSnapshot, post_id: &str) {
        append_record(
            path,
            &build_record(
                1,
                format!("agent-channel-post-event:{post_id}"),
                "agent_control_pending_batch".into(),
                BTreeSet::new(),
                snapshot,
            )
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn legacy_ordinary_archive_recovers_original_acceptance_without_writing_then_persists() {
        for author in ["main", "old-author"] {
            let path = temp_journal(author);
            let (mut snapshot, post_id) = legacy_post_snapshot(author);
            let original_time = snapshot
                .runs
                .iter()
                .find(|r| r.spec.id.as_str() == "old-reader")
                .unwrap()
                .pending_message_history[0]
                .queued_at_ms;
            append_legacy_post(&path, snapshot.clone(), &post_id);
            // One original receipt and all current subscriptions disappear before upgrade.
            for run in &mut snapshot.runs {
                run.spec.subscriptions.clear();
                if run.spec.id.as_str() == "old-reader" {
                    run.pending_message_history.clear();
                    run.pending_messages.clear();
                }
            }
            append_record(
                &path,
                &build_record(
                    2,
                    "old-retention".into(),
                    "legacy".into(),
                    BTreeSet::new(),
                    snapshot,
                )
                .unwrap(),
            )
            .unwrap();
            let original = fs::read(&path).unwrap();
            let recovered = DurableAgentSupervisor::open(&path).unwrap();
            let (view, _, order) = recovered.snapshot_with_channel_history().unwrap();
            let post = &view.channel_archive_posts[0];
            assert_eq!(post.post_id, post_id);
            assert_eq!(
                post.sender.as_ref().map(AgentId::as_str),
                if author == "main" { None } else { Some(author) }
            );
            assert_eq!(post.created_at_ms, original_time);
            assert_eq!(post.legacy_source_sequence, Some(1));
            assert_eq!(post.delivery.as_ref().unwrap().recipients.len(), 2);
            assert!(!post.delivery.as_ref().unwrap().retained_outgoing_copy);
            assert_eq!(order[&post_id], 1);
            assert_eq!(fs::read(&path).unwrap(), original);
            // A normal atomic retention commit persists the derived archive even
            // as every remaining mailbox and the publisher's run are removed.
            recovered
                .commit("persist-backfill", "checkpoint", |orch| {
                    let mut next = orch.snapshot();
                    next.runs.clear();
                    *orch = AgentOrchestrator::from_snapshot(next)?;
                    Ok(())
                })
                .unwrap();
            let independent = DurableAgentSupervisor::open(&path).unwrap();
            let (later, _, order) = independent.snapshot_with_channel_history().unwrap();
            assert_eq!(later.channel_archive_posts, view.channel_archive_posts);
            assert!(later.runs.is_empty());
            assert_eq!(
                order[&post_id], 1,
                "backfill persistence must not move the post"
            );
            assert!(fs::read(&path).unwrap().starts_with(&original));
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn legacy_archive_does_not_resurrect_fully_removed_or_ambiguous_posts() {
        for ambiguous in [false, true] {
            let path = temp_journal("legacy-not-provable");
            let (mut snapshot, post_id) = legacy_post_snapshot("main");
            if ambiguous {
                let mut old = AgentOrchestrator::from_snapshot(snapshot).unwrap();
                old.fork(spec("main"), true).unwrap();
                snapshot = old.snapshot();
            }
            append_legacy_post(&path, snapshot.clone(), &post_id);
            if !ambiguous {
                for run in &mut snapshot.runs {
                    run.pending_message_history.clear();
                    run.pending_messages.clear();
                }
                append_record(
                    &path,
                    &build_record(
                        2,
                        "remove-all".into(),
                        "legacy".into(),
                        BTreeSet::new(),
                        snapshot,
                    )
                    .unwrap(),
                )
                .unwrap();
            }
            assert!(
                DurableAgentSupervisor::open(&path)
                    .unwrap()
                    .snapshot()
                    .unwrap()
                    .channel_archive_posts
                    .is_empty()
            );
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn legacy_archive_rejects_conflicting_original_and_retained_copies() {
        for original_conflict in [false, true] {
            let path = temp_journal("legacy-conflict");
            let (mut snapshot, post_id) = legacy_post_snapshot("main");
            let corrupt = |snapshot: &mut AgentOrchestratorSnapshot| {
                snapshot
                    .runs
                    .iter_mut()
                    .find(|r| r.spec.id.as_str() == "old-other")
                    .unwrap()
                    .pending_message_history[0]
                    .content
                    .push_str(" changed");
            };
            if original_conflict {
                corrupt(&mut snapshot);
            }
            append_legacy_post(&path, snapshot.clone(), &post_id);
            if !original_conflict {
                corrupt(&mut snapshot);
                append_record(
                    &path,
                    &build_record(
                        2,
                        "changed-copy".into(),
                        "legacy".into(),
                        BTreeSet::new(),
                        snapshot,
                    )
                    .unwrap(),
                )
                .unwrap();
            }
            assert!(DurableAgentSupervisor::open(&path).is_err());
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn legacy_archive_rejects_forged_provenance_even_with_a_valid_checksum() {
        for field in [
            "sequence",
            "content",
            "recipient",
            "timestamp",
            "outbox",
            "members",
            "missing-source",
        ] {
            let path = temp_journal(field);
            let (snapshot, post_id) = legacy_post_snapshot("old-author");
            append_legacy_post(&path, snapshot, &post_id);
            let mut derived = DurableAgentSupervisor::open(&path)
                .unwrap()
                .snapshot()
                .unwrap();
            assert_eq!(derived.channel_archive_posts.len(), 1);
            let post = &mut derived.channel_archive_posts[0];
            match field {
                "sequence" => post.legacy_source_sequence = Some(2),
                "content" => post.content.push_str(" forged"),
                "recipient" => post.delivery.as_mut().unwrap().recipients.clear(),
                "timestamp" => post.created_at_ms += 1,
                "outbox" => post.delivery.as_mut().unwrap().retained_outgoing_copy = true,
                "members" => {
                    post.member_ids.clear();
                }
                "missing-source" => {
                    fs::remove_file(&path).unwrap();
                    post.legacy_source_sequence = Some(1);
                    append_record(
                        &path,
                        &build_record(
                            1,
                            "unrelated".into(),
                            "checkpoint".into(),
                            BTreeSet::new(),
                            AgentOrchestrator::new().snapshot(),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                }
                _ => unreachable!(),
            }
            append_record(
                &path,
                &build_record(
                    2,
                    "forged-backfill".into(),
                    "checkpoint".into(),
                    BTreeSet::new(),
                    derived,
                )
                .unwrap(),
            )
            .unwrap();
            assert!(
                DurableAgentSupervisor::open(&path).is_err(),
                "must reject {field}"
            );
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn legacy_archive_skips_unverifiable_receipt_identity() {
        let path = temp_journal("legacy-invalid-receipt");
        let (mut snapshot, post_id) = legacy_post_snapshot("main");
        let record = &mut snapshot
            .runs
            .iter_mut()
            .find(|r| r.spec.id.as_str() == "old-other")
            .unwrap()
            .pending_message_history[0];
        record.message_id = format!("agent-channel:{post_id}:old-other:{}", "0".repeat(64));
        append_legacy_post(&path, snapshot, &post_id);
        assert!(
            DurableAgentSupervisor::open(&path)
                .unwrap()
                .snapshot()
                .unwrap()
                .channel_archive_posts
                .is_empty()
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn legacy_archive_recovers_outbox_only_posts_and_verifies_outbox_ownership() {
        for forged_owner in [false, true] {
            let path = temp_journal("legacy-outbox-only");
            let (mut snapshot, post_id) = legacy_post_snapshot("old-author");
            for run in &mut snapshot.runs {
                run.pending_message_history.clear();
                run.pending_messages.clear();
            }
            let author = AgentId::new("old-author").unwrap();
            snapshot
                .runs
                .iter_mut()
                .find(|run| run.spec.id == author)
                .unwrap()
                .outbox
                .push(crate::AgentMessage {
                    from: if forged_owner {
                        AgentId::new("old-other").unwrap()
                    } else {
                        author.clone()
                    },
                    to: AgentId::new("channel-legacy-post").unwrap(),
                    content:
                        "[Agent channel #channel-legacy-post from old-author]\noriginal report"
                            .into(),
                    message_type: crate::MessageType::Custom(format!(
                        "agent-channel:{post_id}:outbox"
                    )),
                    timestamp_ms: 123,
                });
            append_legacy_post(&path, snapshot, &post_id);
            let supervisor = DurableAgentSupervisor::open(&path).unwrap();
            let recovered = supervisor.snapshot().unwrap();
            if forged_owner {
                assert!(recovered.channel_archive_posts.is_empty());
            } else {
                let post = &recovered.channel_archive_posts[0];
                assert_eq!(post.sender, Some(author));
                assert_eq!(post.created_at_ms, 123);
                let delivery = post.delivery.as_ref().unwrap();
                assert!(delivery.recipients.is_empty());
                assert!(delivery.retained_outgoing_copy);
                supervisor
                    .commit("persist-outbox-recovery", "checkpoint", |_| Ok(()))
                    .unwrap();
                assert_eq!(
                    DurableAgentSupervisor::open(&path)
                        .unwrap()
                        .snapshot()
                        .unwrap(),
                    recovered
                );
            }
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn legacy_archive_invalid_mutation_cannot_poison_a_live_journal() {
        let path = temp_journal("legacy-atomic-validation");
        let (snapshot, post_id) = legacy_post_snapshot("main");
        append_legacy_post(&path, snapshot, &post_id);
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        let before = fs::read(&path).unwrap();
        for mutation in ["body", "new-source", "remove-source"] {
            assert!(
                supervisor
                    .commit(format!("reject-{mutation}"), "checkpoint", |orch| {
                        let mut next = orch.snapshot();
                        let post = &mut next.channel_archive_posts[0];
                        match mutation {
                            "body" => post.content.push_str(" changed"),
                            "new-source" => post.legacy_source_sequence = Some(2),
                            "remove-source" => post.legacy_source_sequence = None,
                            _ => unreachable!(),
                        }
                        *orch = AgentOrchestrator::from_snapshot(next)?;
                        Ok(())
                    })
                    .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(
                supervisor.snapshot().unwrap().channel_archive_posts[0].legacy_source_sequence,
                Some(1)
            );
        }
        supervisor
            .commit("valid-after-rejections", "checkpoint", |_| Ok(()))
            .unwrap();
        assert!(DurableAgentSupervisor::open(&path).is_ok());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_index_reuses_verified_bytes_and_restores_uncommitted_memory_changes() {
        let path = temp_journal("read-index-hits");
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        supervisor
            .commit("seed-index", "fork", |orch| {
                orch.fork(spec("indexed-agent"), true)
            })
            .unwrap();
        let expected = supervisor.snapshot_with_channel_history().unwrap();
        let index = supervisor
            .read_index
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        let before = fs::read(&path).unwrap();
        for _ in 0..5 {
            assert_eq!(
                supervisor.snapshot_with_channel_history().unwrap(),
                expected
            );
            assert!(Arc::ptr_eq(
                &index,
                supervisor.read_index.lock().unwrap().as_ref().unwrap()
            ));
        }
        // The existing public in-memory handle is not an alternate authority.
        supervisor
            .orchestrator()
            .lock()
            .unwrap()
            .fork(spec("uncommitted-agent"), true)
            .unwrap();
        assert_eq!(supervisor.snapshot().unwrap(), expected.0);
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_index_checks_content_even_when_length_and_modified_time_match() {
        let path = temp_journal("read-index-same-metadata");
        let mut orch = AgentOrchestrator::new();
        let mut item = spec("indexed-agent");
        item.prompt = "initial".into();
        orch.fork(item, true).unwrap();
        let original_record = build_record(
            1,
            "index-seed".into(),
            "cache-good".into(),
            BTreeSet::new(),
            orch.snapshot(),
        )
        .unwrap();
        append_record(&path, &original_record).unwrap();
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        let original = fs::read(&path).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let initial_index = supervisor
            .read_index
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        let corrupt = String::from_utf8(original.clone())
            .unwrap()
            .replace("cache-good", "cache-evil");
        assert_eq!(corrupt.len(), original.len());
        fs::write(&path, corrupt).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(supervisor.snapshot().is_err());
        assert!(supervisor.snapshot_with_channel_history().is_err());
        assert!(supervisor.committed_event_state("index-seed").is_err());
        assert!(
            supervisor
                .committed_event_state("absent-index-event")
                .is_err()
        );
        assert!(
            supervisor
                .commit("must-not-use-stale-cache", "checkpoint", |_| Ok(()))
                .is_err()
        );
        // An authorized replacement with the same metadata must produce a new view.
        let mut changed = original_record.orchestrator.clone();
        changed.runs[0].spec.prompt = "changed".into();
        let record = build_record(
            1,
            "index-seed".into(),
            "cache-good".into(),
            BTreeSet::new(),
            changed,
        )
        .unwrap();
        fs::write(
            &path,
            format!("{}\n", serde_json::to_string(&record).unwrap()),
        )
        .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), original.len() as u64);
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            supervisor.snapshot().unwrap().runs[0].spec.prompt,
            "changed"
        );
        assert!(!Arc::ptr_eq(
            &initial_index,
            supervisor.read_index.lock().unwrap().as_ref().unwrap()
        ));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_index_refreshes_independent_commits_receipts_and_first_message_order() {
        let path = temp_journal("read-index-independent-writer");
        let reader = DurableAgentSupervisor::open(&path).unwrap();
        let writer = DurableAgentSupervisor::open(&path).unwrap();
        let agent = AgentId::new("index-reader").unwrap();
        writer
            .commit("seed-reader", "fork", |orch| {
                orch.fork(spec(agent.as_str()), true)
            })
            .unwrap();
        writer
            .commit("queue-reader", "pending", |orch| {
                orch.queue_pending_message_with_id(&agent, "indexed-message", "report")
            })
            .unwrap();
        let first = reader.snapshot_with_pending_message_sequences().unwrap();
        assert_eq!(first.1[&agent]["indexed-message"], 2);
        let initial_index = reader.read_index.lock().unwrap().as_ref().unwrap().clone();
        writer
            .commit("lease-reader", "lease", |orch| {
                orch.lease_next_pending_message(&agent).map(|_| ())
            })
            .unwrap();
        writer
            .commit("ack-reader", "ack-receipt", |orch| {
                orch.ack_pending_message(&agent, "indexed-message")
            })
            .unwrap();
        let next = reader.snapshot_with_pending_message_sequences().unwrap();
        assert_eq!(next.1[&agent]["indexed-message"], 2);
        assert!(
            next.0.runs[0].pending_message_history[0]
                .acked_at_ms
                .is_some()
        );
        assert!(!Arc::ptr_eq(
            &initial_index,
            reader.read_index.lock().unwrap().as_ref().unwrap()
        ));
        assert_eq!(
            reader.pending_sequences().unwrap(),
            writer.pending_sequences().unwrap()
        );
        reader.ack(1, "index-supervisor-ack").unwrap();
        assert_eq!(
            reader.pending_sequences().unwrap(),
            writer.pending_sequences().unwrap()
        );
        let before = fs::read(&path).unwrap();
        assert_eq!(
            DurableAgentSupervisor::open(&path)
                .unwrap()
                .snapshot_with_channel_history()
                .unwrap(),
            reader.snapshot_with_channel_history().unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_index_does_not_return_stale_state_after_truncation_removal_or_partial_append() {
        let path = temp_journal("read-index-replacement");
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        supervisor
            .commit("seed-index-replacement", "fork", |orch| {
                orch.fork(spec("original-agent"), true)
            })
            .unwrap();
        let original = fs::read(&path).unwrap();
        supervisor.snapshot().unwrap();
        let mut partial = original.clone();
        partial.extend_from_slice(b"{\"version\":");
        fs::write(&path, partial).unwrap();
        assert!(supervisor.snapshot_with_channel_history().is_err());
        fs::write(&path, &original).unwrap();
        assert_eq!(supervisor.snapshot().unwrap().runs.len(), 1);
        fs::write(&path, b"").unwrap();
        let empty = supervisor.snapshot_with_channel_history().unwrap();
        assert!(empty.0.runs.is_empty() && empty.1.is_empty() && empty.2.is_empty());
        assert_eq!(supervisor.next_sequence().unwrap(), 1);
        fs::remove_file(&path).unwrap();
        assert!(supervisor.snapshot().unwrap().runs.is_empty());
        supervisor
            .commit("recreate-index-journal", "fork", |orch| {
                orch.fork(spec("replacement-agent"), true)
            })
            .unwrap();
        assert_eq!(
            supervisor.snapshot().unwrap().runs[0].spec.id.as_str(),
            "replacement-agent"
        );
        assert_eq!(supervisor.next_sequence().unwrap(), 2);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn poisoned_read_index_is_discarded_and_rebuilt_from_verified_journal() {
        let path = temp_journal("read-index-poison");
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        supervisor
            .commit("seed-poisoned-index", "fork", |orch| {
                orch.fork(spec("recover-index"), true)
            })
            .unwrap();
        let expected = supervisor.snapshot_with_channel_history().unwrap();
        let before = fs::read(&path).unwrap();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _cache = supervisor.read_index.lock().unwrap();
            panic!("simulate a failed reader while holding only the rebuildable index");
        }));
        assert!(poisoned.is_err());
        assert!(supervisor.read_index.is_poisoned());
        assert_eq!(
            supervisor.snapshot_with_channel_history().unwrap(),
            expected
        );
        assert!(!supervisor.read_index.is_poisoned());
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn caller_event_pages_reauthorize_tree_and_metadata_from_one_verified_state() {
        let path = temp_journal("scoped-event-view");
        let reader = DurableAgentSupervisor::open(&path).unwrap();
        let caller = AgentId::new("caller").unwrap();
        let child = AgentId::new("child").unwrap();
        let other = AgentId::new("other").unwrap();
        reader
            .commit("seed", "test-host-seed", |orch| {
                for id in [&caller, &child, &other] {
                    orch.fork(spec(id.as_str()), true)?;
                }
                orch.get_run_mut(&child).unwrap().control_parent = Some(caller.clone());
                Ok(())
            })
            .unwrap();
        let (before, old_visible) = reader.event_page_for_caller(0, 100, Some(&caller)).unwrap();
        assert_eq!(old_visible, BTreeSet::from([child.clone()]));
        assert!(!before.events.is_empty());
        let independent = DurableAgentSupervisor::open(&path).unwrap();
        independent
            .commit("revoked", "test-host-reparent", |orch| {
                orch.get_run_mut(&child).unwrap().control_parent = Some(other.clone());
                orch.update_progress(&child, 77, 100)
            })
            .unwrap();
        // The old host-supplied-ID API cannot revoke a set the host cached.
        assert!(
            reader
                .event_page_for_agents(before.next_cursor, 100, &old_visible)
                .unwrap()
                .total_events
                > before.total_events
        );
        let (after, visible) = reader.event_page_for_caller(0, 100, Some(&caller)).unwrap();
        assert!(visible.is_empty());
        assert_eq!(after.total_events, 0);
        assert!(after.events.is_empty());
        assert!(
            reader
                .event_page_for_caller(before.next_cursor, 100, Some(&caller))
                .is_err()
        );
        independent
            .commit("caller-ended", "test-host-complete", |orch| {
                orch.mark_finished(&caller)
            })
            .unwrap();
        assert!(reader.event_page_for_caller(0, 100, Some(&caller)).is_err());
        let (main, main_visible) = reader.event_page_for_caller(0, 100, None).unwrap();
        assert_eq!(main_visible.len(), 3);
        assert!(main.events.iter().any(
            |event| matches!(event, crate::AgentLifecycleEvent::Finished {id} if id==&caller)
        ));
        let bytes = fs::read(&path).unwrap();
        assert!(reader.event_page_for_caller(0, 0, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut corrupt = bytes.clone();
        corrupt.extend_from_slice(b"{partial");
        fs::write(&path, &corrupt).unwrap();
        assert!(reader.event_page_for_caller(0, 100, None).is_err());
        fs::write(&path, &bytes).unwrap();
        assert_eq!(reader.event_page_for_caller(0, 100, None).unwrap().0, main);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn absent_acceptance_index_observes_new_independent_events_and_retains_original_state() {
        let path = temp_journal("absent-acceptance-refresh");
        let reader = DurableAgentSupervisor::open(&path).unwrap();
        let writer = DurableAgentSupervisor::open(&path).unwrap();
        let initial = fs::read(&path).unwrap_or_default();
        assert!(
            reader
                .committed_event_state("future-acceptance")
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read(&path).unwrap_or_default(), initial);
        writer
            .commit("future-acceptance", "fork", |orch| {
                orch.fork(spec("accepted-agent"), true)
            })
            .unwrap();
        let original = writer.snapshot().unwrap();
        assert_eq!(
            reader.committed_event_state("future-acceptance").unwrap(),
            Some(("fork".into(), original.clone()))
        );
        writer
            .commit("later-acceptance", "fork", |orch| {
                orch.fork(spec("later-agent"), true)
            })
            .unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(
            reader.committed_event_state("future-acceptance").unwrap(),
            Some(("fork".into(), original))
        );
        assert!(
            reader
                .committed_event_state("never-accepted")
                .unwrap()
                .is_none()
        );
        assert_eq!(reader.snapshot().unwrap().runs.len(), 2);
        assert_eq!(fs::read(&path).unwrap(), before);
        // A partial append cannot make a cached absence authoritative.
        let mut partial = before.clone();
        partial.extend_from_slice(b"{partial-event");
        fs::write(&path, &partial).unwrap();
        assert!(reader.committed_event_state("never-accepted").is_err());
        assert!(reader.committed_event_state("future-acceptance").is_err());
        fs::write(&path, &before).unwrap();
        assert!(
            reader
                .committed_event_state("never-accepted")
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn read_index_repeated_channel_reads_have_a_measurable_replay_baseline() {
        let path = temp_journal("read-index-timing");
        let mut orch = AgentOrchestrator::new();
        let agent = AgentId::new("timed-agent").unwrap();
        orch.fork(spec(agent.as_str()), true).unwrap();
        for number in 0..8 {
            orch.queue_pending_message_with_id(&agent, format!("timed-{number}"), "r".repeat(2048))
                .unwrap();
        }
        for sequence in 1..=128 {
            append_record(
                &path,
                &build_record(
                    sequence,
                    format!("timing-{sequence}"),
                    "checkpoint".into(),
                    BTreeSet::new(),
                    orch.snapshot(),
                )
                .unwrap(),
            )
            .unwrap();
        }
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        let expected = supervisor.snapshot_with_channel_history().unwrap();
        let index = supervisor
            .read_index
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            let recovered = recover_journal_observing(&path, |_| {}).unwrap();
            assert_eq!(recovered.orchestrator.snapshot(), expected.0);
        }
        let replay_time = started.elapsed();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            assert_eq!(
                supervisor.snapshot_with_channel_history().unwrap(),
                expected
            );
            assert!(Arc::ptr_eq(
                &index,
                supervisor.read_index.lock().unwrap().as_ref().unwrap()
            ));
        }
        let indexed_time = started.elapsed();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            assert!(
                supervisor
                    .committed_event_state("missing-compatibility-event")
                    .unwrap()
                    .is_none()
            );
            assert!(Arc::ptr_eq(
                &index,
                supervisor.read_index.lock().unwrap().as_ref().unwrap()
            ));
        }
        let absent_time = started.elapsed();
        println!(
            "read-index timing: bytes={} records=128 reads=20 replay_us={} verified_index_us={} absent_acceptance_us={}",
            fs::metadata(&path).unwrap().len(),
            replay_time.as_micros(),
            indexed_time.as_micros(),
            absent_time.as_micros()
        );
        // No wall-clock threshold: timing is evidence for this fixture, not a
        // flaky CI gate or a claim about growing/writing journals.
        let _ = fs::remove_file(path);
    }

    #[test]
    fn new_snapshot_fields_must_skip_default_serialization_to_keep_old_checksums() {
        #[derive(Serialize, Deserialize)]
        struct Old {
            a: u32,
        }
        #[derive(Serialize, Deserialize)]
        struct NewAlwaysSerialized {
            a: u32,
            #[serde(default)]
            added: u32,
        }
        #[derive(Serialize, Deserialize)]
        struct NewSkipsDefault {
            a: u32,
            #[serde(default, skip_serializing_if = "is_zero")]
            added: u32,
        }
        fn is_zero(value: &u32) -> bool {
            *value == 0
        }
        let old_bytes = serde_json::to_vec(&Old { a: 7 }).expect("old");
        let digest = |bytes: &[u8]| blake3::hash(bytes).to_hex().to_string();

        let always: NewAlwaysSerialized = serde_json::from_slice(&old_bytes).expect("read old");
        assert_ne!(
            digest(&serde_json::to_vec(&always).expect("re-serialize")),
            digest(&old_bytes),
            "a default field that is always serialized changes the checksum of old records"
        );
        let skips: NewSkipsDefault = serde_json::from_slice(&old_bytes).expect("read old");
        assert_eq!(
            digest(&serde_json::to_vec(&skips).expect("re-serialize")),
            digest(&old_bytes),
            "a default field skipped when default keeps the checksum of old records"
        );

        // 真实记录：当前代码写出的记录读回后校验和必须仍然有效。
        let path = temp_journal("compat-baseline");
        let supervisor = DurableAgentSupervisor::open(&path).expect("open");
        supervisor
            .commit("create-agent", "fork", |orchestrator| {
                orchestrator.fork(spec("agent-compat"), true)
            })
            .expect("commit");
        drop(supervisor);
        let line = fs::read_to_string(&path)
            .expect("read")
            .lines()
            .next()
            .expect("line")
            .to_string();
        let record: SupervisorJournalRecord = serde_json::from_str(&line).expect("parse");
        assert_eq!(
            checksum_for_record(&record).expect("checksum"),
            record.checksum
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn recovery_rejects_checksum_corruption_and_sequence_gaps() {
        let path = temp_journal("corrupt");
        let supervisor = DurableAgentSupervisor::open(&path).expect("open supervisor");
        supervisor
            .commit("create-agent", "fork", |orchestrator| {
                orchestrator.fork(spec("agent-corrupt"), true)
            })
            .expect("commit create");
        drop(supervisor);
        let mut value: serde_json::Value = serde_json::from_str(
            fs::read_to_string(&path)
                .expect("read journal")
                .lines()
                .next()
                .expect("journal line"),
        )
        .expect("parse journal");
        value["sequence"] = serde_json::json!(2);
        fs::write(
            &path,
            format!("{}\n", serde_json::to_string(&value).expect("encode")),
        )
        .expect("corrupt journal");
        assert!(DurableAgentSupervisor::open(&path).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn independent_supervisors_serialize_cross_process_style_commits() {
        let path = temp_journal("cross-process");
        let first = DurableAgentSupervisor::open(&path).expect("open first supervisor");
        let second = DurableAgentSupervisor::open(&path).expect("open second supervisor");
        let first_thread = std::thread::spawn(move || {
            first
                .commit("first-create", "fork", |orchestrator| {
                    orchestrator.fork(spec("agent-first"), true)
                })
                .expect("first commit")
        });
        let second_thread = std::thread::spawn(move || {
            second
                .commit("second-create", "fork", |orchestrator| {
                    orchestrator.fork(spec("agent-second"), true)
                })
                .expect("second commit")
        });
        let first_commit = first_thread.join().expect("join first");
        let second_commit = second_thread.join().expect("join second");
        assert_ne!(first_commit.sequence, second_commit.sequence);
        assert_eq!(
            [first_commit.sequence, second_commit.sequence]
                .into_iter()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([1, 2])
        );
        let recovered = DurableAgentSupervisor::open(&path).expect("recover both commits");
        let snapshot = recovered.snapshot().expect("snapshot both commits");
        assert_eq!(snapshot.runs.len(), 2);
        assert_eq!(recovered.next_sequence().expect("next sequence"), 3);
        let _ = fs::remove_file(path.with_extension("lock"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn message_sequence_snapshot_uses_first_commit_and_preserves_existing_journal() {
        let path = temp_journal("message-sequence-snapshot");
        let supervisor = DurableAgentSupervisor::open(&path).unwrap();
        let first = AgentId::new("order-first").unwrap();
        let second = AgentId::new("order-second").unwrap();
        supervisor
            .commit("create-ordered-workers", "create", |orchestrator| {
                orchestrator.fork(spec(first.as_str()), true)?;
                orchestrator.fork(spec(second.as_str()), true)
            })
            .unwrap();
        let queued_first = supervisor
            .commit("first-ordered-message", "pending", |orchestrator| {
                orchestrator.queue_pending_message_with_id(&first, "shared-id", "first message")
            })
            .unwrap();
        let queued_second = supervisor
            .commit("second-ordered-message", "pending", |orchestrator| {
                // IDs are scoped by recipient: the same text ID is not a global identity.
                orchestrator.queue_pending_message_with_id(&second, "shared-id", "second recipient")
            })
            .unwrap();
        let queued_followup = supervisor
            .commit("followup-ordered-message", "pending", |orchestrator| {
                orchestrator.queue_pending_message_with_id(
                    &first,
                    "followup-id",
                    "followup message",
                )
            })
            .unwrap();
        supervisor
            .commit("adjust-message-clock", "clock", |orchestrator| {
                let run = orchestrator.get_run_mut(&first).unwrap();
                run.pending_message_history[0].queued_at_ms = 9_000;
                run.pending_message_history[1].queued_at_ms = 1;
                Ok(())
            })
            .unwrap();
        let before = fs::read(&path).unwrap();
        let restored = DurableAgentSupervisor::open(&path).unwrap();
        let (snapshot, sequences) = restored.snapshot_with_pending_message_sequences().unwrap();
        assert_eq!(sequences[&first]["shared-id"], queued_first.sequence);
        assert_eq!(sequences[&second]["shared-id"], queued_second.sequence);
        assert_eq!(sequences[&first]["followup-id"], queued_followup.sequence);
        assert!(queued_followup.sequence > queued_first.sequence);
        assert_eq!(snapshot, supervisor.snapshot().unwrap());
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "derived ordering must not rewrite an old journal or its checksums"
        );

        let corrupted = String::from_utf8(before)
            .unwrap()
            .replace("first message", "tampered message");
        fs::write(&path, corrupted).unwrap();
        assert!(
            restored.snapshot_with_pending_message_sequences().is_err(),
            "ordering must not expose a snapshot from a journal that fails checksum validation"
        );
        drop(restored);
        drop(supervisor);
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn independent_supervisors_serialize_one_agent_worker_lifecycle() {
        let path = temp_journal("agent-worker-lock");
        let first = DurableAgentSupervisor::open(&path).expect("open first supervisor");
        let second = DurableAgentSupervisor::open(&path).expect("open second supervisor");
        let agent_id = AgentId::new(format!("shared-worker/../:{}", "worker".repeat(100)))
            .expect("arbitrary long Agent ID remains valid");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_id = agent_id.clone();
        let first_thread = std::thread::spawn(move || {
            first
                .with_agent_worker_lock(&first_id, || {
                    entered_tx.send(()).expect("signal first owns lock");
                    release_rx.recv().expect("wait for release");
                })
                .expect("first worker lock");
        });
        entered_rx.recv().expect("first worker acquired lock");

        let second_entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second_entered_worker = second_entered.clone();
        let second_thread = std::thread::spawn(move || {
            second
                .with_agent_worker_lock(&agent_id, || {
                    second_entered_worker.store(true, std::sync::atomic::Ordering::SeqCst);
                })
                .expect("second worker lock");
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !second_entered.load(std::sync::atomic::Ordering::SeqCst),
            "a second supervisor must wait while one worker lifecycle owns the Agent lock"
        );
        release_tx.send(()).expect("release first lock");
        first_thread.join().expect("join first worker");
        second_thread.join().expect("join second worker");
        assert!(second_entered.load(std::sync::atomic::Ordering::SeqCst));

        let worker_lock_dir = path.parent().unwrap().join(format!(
            ".{}.workers",
            path.file_name().unwrap().to_string_lossy()
        ));
        let _ = fs::remove_dir_all(worker_lock_dir);
        let _ = fs::remove_file(path.with_extension("lock"));
        let _ = fs::remove_file(path);
    }

    #[test]
    #[ignore = "helper invoked only by the worker lock subprocess regression"]
    fn agent_worker_lock_subprocess_helper() {
        let root =
            PathBuf::from(std::env::var_os("POEM_TEST_WORKER_LOCK_ROOT").expect("test root"));
        let supervisor = DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap();
        supervisor
            .with_agent_worker_lock(&AgentId::new("subprocess-worker").unwrap(), || {
                fs::write(root.join("lock-acquired"), b"ready").unwrap();
                // The parent terminates this child to verify OS crash-release behavior.
                // Bound this wait so a failed parent cannot leave a permanent test process.
                std::thread::sleep(std::time::Duration::from_secs(10));
            })
            .unwrap();
    }

    #[test]
    fn agent_worker_lock_excludes_another_process_and_is_released_on_exit() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        struct TestChild(std::process::Child);
        impl Drop for TestChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let root = temp_journal("worker-lock-process").with_extension("test-dir");
        fs::create_dir_all(&root).unwrap();
        let mut child = TestChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "supervisor::tests::agent_worker_lock_subprocess_helper",
                    "--ignored",
                    "--nocapture",
                ])
                .env("POEM_TEST_WORKER_LOCK_ROOT", &root)
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !root.join("lock-acquired").is_file() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "lock holder exited before acquiring the worker lock"
            );
            assert!(Instant::now() < deadline, "child did not acquire lock");
            std::thread::sleep(Duration::from_millis(10));
        }

        let supervisor = DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap();
        let (attempt_tx, attempt_rx) = std::sync::mpsc::channel();
        let (acquired_tx, acquired_rx) = std::sync::mpsc::channel();
        let contender = std::thread::spawn(move || {
            attempt_tx.send(()).unwrap();
            supervisor
                .with_agent_worker_lock(&AgentId::new("subprocess-worker").unwrap(), || {
                    acquired_tx.send(()).unwrap();
                })
                .unwrap();
        });
        attempt_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            matches!(
                acquired_rx.recv_timeout(Duration::from_millis(100)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ),
            "a worker in another OS process must keep the contender out"
        );
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        acquired_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("process exit must release the worker lock for recovery");
        contender.join().unwrap();
        let _ = fs::remove_dir_all(root);
    }
}
