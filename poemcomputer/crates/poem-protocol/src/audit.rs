use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_IN_MEMORY_EVENTS: usize = 2_048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboundAuditChannel {
    Api,
    Web,
    Mcp,
    OAuth,
    Proxy,
    Helper,
    Browser,
    Computer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundAuditEvent {
    pub timestamp_ms: u128,
    pub channel: OutboundAuditChannel,
    pub operation: String,
    pub target: String,
    pub transport: Option<String>,
    pub outcome: String,
    pub detail: Option<String>,
}

impl OutboundAuditEvent {
    pub fn new(
        channel: OutboundAuditChannel,
        operation: impl Into<String>,
        target: impl Into<String>,
        outcome: impl Into<String>,
    ) -> Self {
        Self {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            channel,
            operation: operation.into(),
            target: target.into(),
            transport: None,
            outcome: outcome.into(),
            detail: None,
        }
    }

    pub fn with_transport(mut self, transport: impl Into<String>) -> Self {
        self.transport = Some(transport.into());
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

#[derive(Default)]
struct OutboundAuditState {
    events: VecDeque<OutboundAuditEvent>,
    durable_path: Option<PathBuf>,
}

static OUTBOUND_AUDIT_STATE: OnceLock<Mutex<OutboundAuditState>> = OnceLock::new();

fn state() -> &'static Mutex<OutboundAuditState> {
    OUTBOUND_AUDIT_STATE.get_or_init(|| Mutex::new(OutboundAuditState::default()))
}

pub fn configure_outbound_audit_log(path: Option<impl AsRef<Path>>) -> Result<(), String> {
    let mut state = state()
        .lock()
        .map_err(|_| "outbound audit state lock poisoned".to_string())?;
    state.durable_path = match path {
        Some(path) => {
            let path = path.as_ref().to_path_buf();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    format!(
                        "create outbound audit directory {} failed: {error}",
                        parent.display()
                    )
                })?;
            }
            Some(path)
        }
        None => None,
    };
    Ok(())
}

pub fn record_outbound_audit(event: OutboundAuditEvent) {
    let Ok(mut state) = state().lock() else {
        return;
    };
    if let Some(path) = state.durable_path.as_ref()
        && let Ok(line) = serde_json::to_string(&event)
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(file, "{line}");
        let _ = file.sync_data();
    }
    state.events.push_back(event);
    while state.events.len() > MAX_IN_MEMORY_EVENTS {
        state.events.pop_front();
    }
}

pub fn outbound_audit_snapshot() -> Vec<OutboundAuditEvent> {
    state()
        .lock()
        .map(|state| state.events.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn clear_outbound_audit() {
    if let Ok(mut state) = state().lock() {
        state.events.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_event_is_retained_and_written_as_jsonl() {
        let path = std::env::temp_dir().join(format!(
            "poem-outbound-audit-{}.jsonl",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        clear_outbound_audit();
        configure_outbound_audit_log(Some(&path)).expect("configure durable audit");
        record_outbound_audit(OutboundAuditEvent::new(
            OutboundAuditChannel::Web,
            "fetch",
            "https://example.test",
            "allowed",
        ));
        assert_eq!(outbound_audit_snapshot().len(), 1);
        let persisted = fs::read_to_string(&path).expect("read durable audit");
        assert!(persisted.contains("example.test"));
        configure_outbound_audit_log(None::<&Path>).expect("disable durable audit");
        let _ = fs::remove_file(path);
    }
}
