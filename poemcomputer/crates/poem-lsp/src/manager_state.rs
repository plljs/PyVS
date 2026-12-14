//! LSP manager 初始化状态机。

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitializationState {
    NotStarted,
    Pending,
    Success,
    Failed { error: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspManagerState {
    pub state: InitializationState,
    pub has_instance: bool,
    generation: u64,
}

impl LspManagerState {
    pub fn new() -> Self {
        Self {
            state: InitializationState::NotStarted,
            has_instance: false,
            generation: 0,
        }
    }

    pub fn initialize(&mut self, bare_mode: bool) -> Option<u64> {
        if bare_mode {
            return None;
        }
        if self.has_instance && !matches!(self.state, InitializationState::Failed { .. }) {
            return None;
        }
        if matches!(self.state, InitializationState::Failed { .. }) {
            self.has_instance = false;
        }
        self.has_instance = true;
        self.state = InitializationState::Pending;
        self.generation += 1;
        Some(self.generation)
    }

    pub fn complete_success(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.state = InitializationState::Success;
        true
    }

    pub fn complete_failure(&mut self, generation: u64, error: impl Into<String>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.state = InitializationState::Failed {
            error: error.into(),
        };
        self.has_instance = false;
        true
    }

    pub(crate) fn connection_failed(&mut self, error: impl Into<String>) {
        self.complete_failure(self.generation, error);
    }

    pub fn reinitialize(&mut self) -> Option<u64> {
        if matches!(self.state, InitializationState::NotStarted) {
            return None;
        }
        self.has_instance = false;
        self.state = InitializationState::NotStarted;
        self.initialize(false)
    }

    pub fn shutdown(&mut self) {
        self.has_instance = false;
        self.state = InitializationState::NotStarted;
        self.generation += 1;
    }

    pub fn is_connected(&self, server_states: &[&str]) -> bool {
        if !self.is_initialized() {
            return false;
        }
        server_states.iter().any(|state| *state != "error")
    }

    pub(crate) fn is_initialized(&self) -> bool {
        matches!(self.state, InitializationState::Success) && self.has_instance
    }

    pub fn status_name(&self) -> &'static str {
        match self.state {
            InitializationState::NotStarted => "not-started",
            InitializationState::Pending => "pending",
            InitializationState::Success => "success",
            InitializationState::Failed { .. } => "failed",
        }
    }
}

impl Default for LspManagerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_state_initializes_and_completes() {
        let mut state = LspManagerState::new();
        let generation = state.initialize(false).unwrap();
        assert_eq!(state.status_name(), "pending");
        assert!(state.complete_success(generation));
        assert_eq!(state.status_name(), "success");
        assert!(state.is_connected(&["error", "running"]));
        assert!(!state.is_connected(&["error"]));
    }

    #[test]
    fn stale_generation_cannot_update_state() {
        let mut state = LspManagerState::new();
        let old = state.initialize(false).unwrap();
        state.shutdown();
        let current = state.initialize(false).unwrap();
        assert!(!state.complete_failure(old, "old error"));
        assert!(state.complete_failure(current, "new error"));
        assert_eq!(state.status_name(), "failed");
        assert!(!state.has_instance);
    }

    #[test]
    fn bare_mode_skips_initialization_and_reinit_needs_prior_start() {
        let mut state = LspManagerState::new();
        assert!(state.initialize(true).is_none());
        assert!(state.reinitialize().is_none());
        state.initialize(false);
        state.complete_success(1);
        assert!(state.reinitialize().is_some());
    }
}
