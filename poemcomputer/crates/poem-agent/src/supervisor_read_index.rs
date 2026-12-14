//! Rebuildable in-memory read projection of a fully verified supervisor journal.
//! A hit requires hashing all current bytes; size/mtime alone never grant trust.
use super::{RecoveredSupervisor, SupervisorJournalRecord, recover_journal_from_reader};
use crate::{AgentError, AgentId, MessageType};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug)]
pub(super) struct VerifiedSupervisorReadIndex {
    fingerprint: Option<blake3::Hash>,
    pub(super) recovered: RecoveredSupervisor,
    pub(super) message_sequences: BTreeMap<AgentId, BTreeMap<String, u64>>,
    pub(super) archive_sequences: BTreeMap<String, u64>,
}

fn io_error(path: &Path, error: io::Error) -> AgentError {
    AgentError::ExecutionFailed {
        reason: format!("cannot verify Agent journal {}: {error}", path.display()),
    }
}

pub(super) fn refresh(
    path: &Path,
    cached: &mut Option<Arc<VerifiedSupervisorReadIndex>>,
) -> Result<Arc<VerifiedSupervisorReadIndex>, AgentError> {
    let mut file = match File::open(path) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error(path, error)),
    };
    let fingerprint = match file.as_mut() {
        Some(file) => {
            let mut hasher = blake3::Hasher::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = file
                    .read(&mut buffer)
                    .map_err(|error| io_error(path, error))?;
                if count == 0 {
                    break;
                }
                hasher.update(&buffer[..count]);
            }
            file.seek(SeekFrom::Start(0))
                .map_err(|error| io_error(path, error))?;
            Some(hasher.finalize())
        }
        None => None,
    };
    if let Some(index) = cached
        .as_ref()
        .filter(|index| index.fingerprint == fingerprint)
    {
        return Ok(index.clone());
    }
    let mut message_sequences = BTreeMap::<AgentId, BTreeMap<String, u64>>::new();
    let mut archive_sequences = BTreeMap::new();
    let mut observe = |record: &SupervisorJournalRecord| {
        for post in &record.orchestrator.channel_archive_posts {
            archive_sequences
                .entry(post.post_id.clone())
                .or_insert(record.sequence);
        }
        for run in &record.orchestrator.runs {
            let recipient = message_sequences.entry(run.spec.id.clone()).or_default();
            for message in &run.pending_message_history {
                recipient
                    .entry(message.message_id.clone())
                    .or_insert(record.sequence);
            }
            for message in &run.outbox {
                if let MessageType::Custom(id) = &message.message_type {
                    if id.starts_with("agent-channel:") {
                        recipient.entry(id.clone()).or_insert(record.sequence);
                    }
                }
            }
        }
    };
    let recovered = match file {
        Some(file) => {
            let mut reader = BufReader::new(HashingReader {
                inner: file,
                hasher: blake3::Hasher::new(),
            });
            let recovered = recover_journal_from_reader(&mut reader, &mut observe)?;
            // Bind the index to exactly the bytes that passed replay validation.
            // A non-cooperating writer changing the file during this miss fails.
            if Some(reader.get_ref().hasher.finalize()) != fingerprint {
                return Err(AgentError::ExecutionFailed {
                    reason: "Agent journal changed while building its read index".into(),
                });
            }
            recovered
        }
        None => recover_journal_from_reader(io::empty(), &mut observe)?,
    };
    for post in recovered.orchestrator.channel_archive_posts() {
        if let Some(sequence) = post.legacy_source_sequence {
            archive_sequences.insert(post.post_id.clone(), sequence);
        }
    }
    let index = Arc::new(VerifiedSupervisorReadIndex {
        fingerprint,
        recovered,
        message_sequences,
        archive_sequences,
    });
    *cached = Some(index.clone());
    Ok(index)
}

struct HashingReader<R> {
    inner: R,
    hasher: blake3::Hasher,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(output)?;
        self.hasher.update(&output[..count]);
        Ok(count)
    }
}
