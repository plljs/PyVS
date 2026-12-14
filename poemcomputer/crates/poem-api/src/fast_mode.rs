use poem_protocol::SessionId;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeCooldownReason {
    RateLimit,
    Overloaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeRuntimeStatus {
    Active,
    Cooldown {
        remaining: Duration,
        reason: FastModeCooldownReason,
    },
    Rejected,
}

#[derive(Debug)]
enum OperationalState {
    Active,
    Cooldown {
        reset_at: Instant,
        reason: FastModeCooldownReason,
    },
    Rejected,
}

#[derive(Debug)]
struct FastModeState {
    operational: OperationalState,
    header_latched_sessions: HashSet<String>,
}

impl Default for FastModeState {
    fn default() -> Self {
        Self {
            operational: OperationalState::Active,
            header_latched_sessions: HashSet::new(),
        }
    }
}

fn state() -> &'static Mutex<FastModeState> {
    static STATE: OnceLock<Mutex<FastModeState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(FastModeState::default()))
}

fn refresh_expired(state: &mut FastModeState) {
    if matches!(
        state.operational,
        OperationalState::Cooldown { reset_at, .. } if Instant::now() >= reset_at
    ) {
        state.operational = OperationalState::Active;
    }
}

pub fn runtime_status() -> FastModeRuntimeStatus {
    let Ok(mut state) = state().lock() else {
        return FastModeRuntimeStatus::Rejected;
    };
    refresh_expired(&mut state);
    match state.operational {
        OperationalState::Active => FastModeRuntimeStatus::Active,
        OperationalState::Cooldown { reset_at, reason } => FastModeRuntimeStatus::Cooldown {
            remaining: reset_at.saturating_duration_since(Instant::now()),
            reason,
        },
        OperationalState::Rejected => FastModeRuntimeStatus::Rejected,
    }
}

pub fn runtime_available() -> bool {
    runtime_status() == FastModeRuntimeStatus::Active
}

pub fn trigger_cooldown(duration: Duration, reason: FastModeCooldownReason) {
    if let Ok(mut state) = state().lock() {
        state.operational = OperationalState::Cooldown {
            reset_at: Instant::now() + duration,
            reason,
        };
    }
}

pub fn reject_until_user_reenables() {
    if let Ok(mut state) = state().lock() {
        state.operational = OperationalState::Rejected;
    }
}

pub fn clear_cooldown() {
    if let Ok(mut state) = state().lock() {
        state.operational = OperationalState::Active;
    }
}

pub fn should_send_beta_header(session_id: &SessionId, fast_requested: bool) -> bool {
    let Ok(mut state) = state().lock() else {
        return false;
    };
    if fast_requested {
        state
            .header_latched_sessions
            .insert(session_id.as_str().to_string());
    }
    state.header_latched_sessions.contains(session_id.as_str())
}

pub fn clear_session_header_latch(session_id: &SessionId) {
    if let Ok(mut state) = state().lock() {
        state.header_latched_sessions.remove(session_id.as_str());
    }
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    if let Ok(mut state) = state().lock() {
        *state = FastModeState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beta_header_latches_for_the_session_while_speed_stays_dynamic() {
        reset_for_tests();
        let session = SessionId::new("fast-latch-session").unwrap();
        assert!(!should_send_beta_header(&session, false));
        assert!(should_send_beta_header(&session, true));
        assert!(should_send_beta_header(&session, false));
        clear_session_header_latch(&session);
        assert!(!should_send_beta_header(&session, false));
    }

    #[test]
    fn cooldown_and_rejection_are_fail_closed_and_clearable() {
        reset_for_tests();
        trigger_cooldown(Duration::from_secs(60), FastModeCooldownReason::RateLimit);
        assert!(!runtime_available());
        reject_until_user_reenables();
        assert_eq!(runtime_status(), FastModeRuntimeStatus::Rejected);
        clear_cooldown();
        assert!(runtime_available());
    }
}
