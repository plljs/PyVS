//! Local MemAgent/DeepSearch facade.
//!
//! This module deliberately keeps orchestration local: search and inference are
//! traits, remote tools are never silently emulated, and the default mode only
//! returns recalled context plus an auditable execution trace.

use crate::{MemoryEntry, MemoryError, MemoryStore};
use std::fmt::{Display, Formatter};
use thiserror::Error;

/// A pluggable candidate-memory searcher.
pub trait MemorySearch: Send + Sync {
    /// Return at most `limit` candidates for `query` in deterministic order.
    fn search(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, MemoryError>;
}

/// Backwards-friendly name for [`MemorySearch`].
pub use MemorySearch as SearchProvider;

impl MemorySearch for MemoryStore {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, MemoryError> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut candidates = self
            .entries()
            .into_iter()
            .filter_map(|entry| {
                let content = entry.content.to_lowercase();
                let score = query
                    .split_whitespace()
                    .filter(|term| content.contains(term))
                    .count();
                (score > 0).then_some((score, entry))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| right.priority.cmp(&left.priority))
                .then_with(|| left.fingerprint.cmp(&right.fingerprint))
        });
        Ok(candidates
            .into_iter()
            .take(limit)
            .map(|(_, entry)| entry)
            .collect())
    }
}

/// A reasoning request supplied to an optional inference implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceRequest {
    pub query: String,
    pub round: usize,
    pub context: Vec<MemoryEntry>,
    pub trace: AgentTrace,
}

/// The only decisions a non-deterministic reasoner may make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InferenceDecision {
    /// Ask the searcher for another query.
    Search { query: String },
    /// Return an answer produced by the configured reasoner.
    Answer { text: String },
    /// Stop without an answer.
    Stop,
}

/// A pluggable inference/reasoning implementation.
pub trait AgentInference: Send + Sync {
    fn infer(&self, request: InferenceRequest) -> Result<InferenceDecision, MemoryError>;
}

/// Backwards-friendly name for [`AgentInference`].
pub use AgentInference as Reasoner;

/// Execution policy for a local agent run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemAgentConfig {
    pub max_rounds: usize,
    pub budget: usize,
    pub max_candidates: usize,
    pub deterministic: bool,
}

impl Default for MemAgentConfig {
    fn default() -> Self {
        Self {
            max_rounds: 3,
            budget: 8,
            max_candidates: 5,
            deterministic: true,
        }
    }
}

/// Stable, auditable description of one orchestration step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStep {
    pub round: usize,
    pub kind: AgentStepKind,
    pub query: String,
    pub candidate_fingerprints: Vec<String>,
    pub budget_before: usize,
    pub budget_after: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentStepKind {
    Recall,
    Reason,
    UnsupportedRemoteTool,
    BudgetExhausted,
}

/// Append-only trace of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentTrace {
    pub steps: Vec<AgentStep>,
}

impl AgentTrace {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Result of local DeepSearch orchestration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeepSearchResult {
    pub query: String,
    pub context: Vec<MemoryEntry>,
    pub answer: Option<String>,
    pub trace: AgentTrace,
    pub rounds: usize,
    pub budget_remaining: usize,
}

impl DeepSearchResult {
    /// Render context using the same MemoryEntry metadata rather than a second schema.
    pub fn formatted_context(&self) -> String {
        format_memory_context(&self.context)
    }
}

/// Explicitly unsupported remote capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedRemoteTool {
    pub tool: String,
}

impl Display for UnsupportedRemoteTool {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "remote tool `{}` is unsupported by local MemAgent",
            self.tool
        )
    }
}

#[derive(Debug, Error)]
pub enum MemAgentError {
    #[error("memory operation failed: {0}")]
    Memory(#[from] MemoryError),
    #[error("{0}")]
    UnsupportedRemoteTool(UnsupportedRemoteTool),
    #[error("agent budget exhausted")]
    BudgetExhausted,
}

/// Local MemAgent facade over a searcher and an optional reasoner.
pub struct MemAgent {
    search: Box<dyn MemorySearch>,
    reasoner: Option<Box<dyn AgentInference>>,
    config: MemAgentConfig,
}

impl MemAgent {
    pub fn new(search: impl MemorySearch + 'static) -> Self {
        Self {
            search: Box::new(search),
            reasoner: None,
            config: MemAgentConfig::default(),
        }
    }

    pub fn with_reasoner(mut self, reasoner: impl AgentInference + 'static) -> Self {
        self.reasoner = Some(Box::new(reasoner));
        self.config.deterministic = false;
        self
    }

    pub fn with_config(mut self, config: MemAgentConfig) -> Self {
        self.config = config;
        self
    }

    pub fn config(&self) -> &MemAgentConfig {
        &self.config
    }

    pub fn run(&self, query: impl Into<String>) -> Result<DeepSearchResult, MemAgentError> {
        let query = query.into();
        if query.trim().is_empty() {
            return Err(MemAgentError::Memory(MemoryError::InvalidInput {
                reason: "agent query cannot be empty".to_string(),
            }));
        }
        let mut budget = self.config.budget;
        let mut trace = AgentTrace::default();
        let mut context = Vec::new();
        let mut current_query = query.clone();
        let mut answer = None;
        let mut rounds = 0;

        for round in 0..self.config.max_rounds {
            if budget == 0 {
                trace.steps.push(AgentStep {
                    round,
                    kind: AgentStepKind::BudgetExhausted,
                    query: current_query.clone(),
                    candidate_fingerprints: Vec::new(),
                    budget_before: 0,
                    budget_after: 0,
                });
                break;
            }
            rounds = round + 1;
            let before = budget;
            budget -= 1;
            let candidates = self
                .search
                .search(&current_query, self.config.max_candidates)?;
            let fingerprints = candidates
                .iter()
                .map(|entry| entry.fingerprint.clone())
                .collect();
            for candidate in candidates {
                if !context
                    .iter()
                    .any(|entry: &MemoryEntry| entry.fingerprint == candidate.fingerprint)
                {
                    context.push(candidate);
                }
            }
            trace.steps.push(AgentStep {
                round,
                kind: AgentStepKind::Recall,
                query: current_query.clone(),
                candidate_fingerprints: fingerprints,
                budget_before: before,
                budget_after: budget,
            });

            if self.config.deterministic {
                break;
            }
            let Some(reasoner) = self.reasoner.as_ref() else {
                break;
            };
            if budget == 0 {
                break;
            }
            let before = budget;
            budget -= 1;
            let decision = reasoner.infer(InferenceRequest {
                query: current_query.clone(),
                round,
                context: context.clone(),
                trace: trace.clone(),
            })?;
            trace.steps.push(AgentStep {
                round,
                kind: AgentStepKind::Reason,
                query: current_query.clone(),
                candidate_fingerprints: context
                    .iter()
                    .map(|entry| entry.fingerprint.clone())
                    .collect(),
                budget_before: before,
                budget_after: budget,
            });
            match decision {
                InferenceDecision::Search { query } if !query.trim().is_empty() => {
                    current_query = query
                }
                InferenceDecision::Answer { text } => {
                    answer = Some(text);
                    break;
                }
                InferenceDecision::Search { .. } | InferenceDecision::Stop => break,
            }
        }

        Ok(DeepSearchResult {
            query,
            context,
            answer,
            trace,
            rounds,
            budget_remaining: budget,
        })
    }

    pub fn invoke_remote_tool(&self, tool: impl Into<String>) -> Result<(), MemAgentError> {
        let tool = tool.into();
        Err(MemAgentError::UnsupportedRemoteTool(
            UnsupportedRemoteTool { tool },
        ))
    }
}

/// Stable human-readable context format based on [`MemoryEntry`] metadata.
pub fn format_memory_context(entries: &[MemoryEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            format!(
                "[{}] source={} priority={} tags={} created_at_ms={} last_accessed_ms={:?}\n{}",
                entry.fingerprint,
                entry.source.display(),
                entry.priority,
                entry.tags.join(","),
                entry.created_at_ms,
                entry.last_accessed_ms,
                entry.content
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> MemoryStore {
        let mut store = MemoryStore::new();
        store.insert(
            MemoryEntry::new("notes/rust.md", "Rust ownership and borrowing")
                .unwrap()
                .with_priority(3)
                .with_tags(vec!["rust".into()]),
        );
        store.insert(MemoryEntry::new("notes/python.md", "Python virtual environments").unwrap());
        store
    }

    #[test]
    fn deterministic_mode_returns_context_and_trace_without_answer() {
        let result = MemAgent::new(store()).run("ownership").unwrap();
        assert!(result.answer.is_none());
        assert_eq!(result.context.len(), 1);
        assert_eq!(result.trace.steps[0].kind, AgentStepKind::Recall);
        assert!(result.formatted_context().contains("priority=3"));
    }

    #[test]
    fn budget_and_round_limits_are_auditable() {
        let config = MemAgentConfig {
            max_rounds: 5,
            budget: 1,
            max_candidates: 5,
            deterministic: true,
        };
        let result = MemAgent::new(store())
            .with_config(config)
            .run("rust")
            .unwrap();
        assert_eq!(result.rounds, 1);
        assert_eq!(result.budget_remaining, 0);
        assert_eq!(result.trace.steps.len(), 1);
    }

    #[test]
    fn remote_tools_fail_explicitly() {
        let error = MemAgent::new(store())
            .invoke_remote_tool("web.search")
            .unwrap_err();
        assert!(matches!(error, MemAgentError::UnsupportedRemoteTool(_)));
        assert!(error.to_string().contains("web.search"));
    }

    struct Answerer;
    impl AgentInference for Answerer {
        fn infer(&self, _request: InferenceRequest) -> Result<InferenceDecision, MemoryError> {
            Ok(InferenceDecision::Answer {
                text: "inferred".into(),
            })
        }
    }

    #[test]
    fn configured_reasoner_may_answer_but_default_never_does() {
        let result = MemAgent::new(store())
            .with_reasoner(Answerer)
            .run("rust")
            .unwrap();
        assert_eq!(result.answer.as_deref(), Some("inferred"));
    }
}
