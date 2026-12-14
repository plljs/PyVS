use super::SessionData;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone)]
pub(super) struct SessionIndexEntry {
    pub(super) id: String,
    pub(super) updated_at: DateTime<Utc>,
}

impl SessionIndexEntry {
    pub(super) fn from_session(session: &SessionData) -> Self {
        Self {
            id: session.id.clone(),
            updated_at: session.updated_at,
        }
    }
}
