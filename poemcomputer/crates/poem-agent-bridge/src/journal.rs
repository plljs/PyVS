use crate::{BridgeEvent, Error, Result};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Append-only sidecar. The original engine retains ownership of its own session database.
pub struct Journal {
    path: PathBuf,
    writer: Mutex<(File, u64)>,
}
impl Journal {
    pub fn create(directory: &Path, bridge_id: &str) -> Result<Self> {
        if uuid::Uuid::parse_str(bridge_id).is_err() {
            return Err(Error::Config("invalid bridge journal identity".into()));
        }
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("{bridge_id}.events.jsonl"));
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        Ok(Self {
            path,
            writer: Mutex::new((file, 0)),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn append(&self, mut event: BridgeEvent) -> Result<BridgeEvent> {
        let mut state = self
            .writer
            .lock()
            .map_err(|_| Error::Protocol("journal lock poisoned".into()))?;
        event.sequence = state.1 + 1;
        let mut bytes = serde_json::to_vec(&event)?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(Error::Protocol("event exceeds journal frame limit".into()));
        }
        bytes.push(b'\n');
        state.0.write_all(&bytes)?;
        state.0.flush()?;
        // Critical state is durable before approval or terminal state is acknowledged.
        if matches!(
            event.kind,
            crate::EventKind::ApprovalRequested
                | crate::EventKind::ApprovalResolved
                | crate::EventKind::Finished
        ) {
            state.0.sync_data()?;
        }
        state.1 = event.sequence;
        Ok(event)
    }
    pub fn read(&self, after: u64, limit: usize) -> Result<Vec<BridgeEvent>> {
        Self::read_path(&self.path, after, limit)
    }
    pub fn read_path(path: &Path, after: u64, limit: usize) -> Result<Vec<BridgeEvent>> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut result = Vec::new();
        let mut page_bytes = 0usize;
        loop {
            let mut line = Vec::new();
            let n = std::io::Read::take(&mut reader, 8 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            if n > 8 * 1024 * 1024 {
                return Err(Error::Protocol("oversized journal frame".into()));
            }
            // A concurrent writer/crash may leave an incomplete final line. Never invent an event.
            if line.last() != Some(&b'\n') {
                break;
            }
            let event: BridgeEvent = serde_json::from_slice(&line)?;
            if event.sequence > after {
                if page_bytes + line.len() > 1024 * 1024 {
                    if result.is_empty() {
                        return Err(Error::Protocol(
                            "event exceeds MCP page budget; read the journal file directly".into(),
                        ));
                    }
                    break;
                }
                page_bytes += line.len();
                result.push(event);
                if result.len() >= limit.clamp(1, 512) {
                    break;
                }
            }
        }
        Ok(result)
    }
}
