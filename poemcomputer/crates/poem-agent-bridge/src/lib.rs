//! Incremental migration: keep the original agent runtime and translate its public wire API.
pub mod config;
pub mod events;
pub mod journal;
pub mod migration;
pub mod session;
pub mod transport;
pub use config::{BridgeConfig, EngineKind};
pub use events::{BridgeEvent, EventKind};
pub use session::{ApprovalDecision, EngineSession};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("bridge configuration: {0}")]
    Config(String),
    #[error("bridge protocol: {0}")]
    Protocol(String),
    #[error("external engine rejected request: {0}")]
    Remote(serde_json::Value),
    #[error("bridge disconnected: {0}")]
    Disconnected(String),
    #[error("bridge request timed out: {0}")]
    Timeout(String),
    #[error("unsupported by this engine: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
pub type Result<T> = std::result::Result<T, Error>;

pub mod host;
