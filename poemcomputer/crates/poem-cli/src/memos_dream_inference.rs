//! API-backed Dream inference using the existing MemOS model factory.
//!
//! This adapter is currently a library building block; the active HTTP Dream
//! path performs its own model call and does not construct this type.

use crate::memos_llm_factory::ModelLlm;
use poem_i18n::{t, t_with_params};
use poem_memory::memos_dream::{DreamContext, DreamInference, DreamInferenceOutput};
use poem_memory::memos_openai::{Completion, Overrides};
use poem_memory::{MemoryEntry, MemoryError};
use serde_json::{Value, json};

pub struct ApiDreamInference {
    model: ModelLlm,
}

impl ApiDreamInference {
    pub fn new(model: ModelLlm) -> Self {
        Self { model }
    }

    fn messages(context: &DreamContext, memories: &[MemoryEntry]) -> Value {
        let memories = memories
            .iter()
            .map(|memory| {
                json!({
                    "source": memory.source.display().to_string(),
                    "content": memory.content,
                    "tags": memory.tags,
                })
            })
            .collect::<Vec<_>>();
        json!([
            {
                "role": "system",
                "content": "You are a memory consolidation assistant. Return only JSON with string fields summary and enrichment. Summarize durable facts and useful connections; do not invent facts."
            },
            {
                "role": "user",
                "content": serde_json::to_string(&json!({
                    "context_id": context.context_id,
                    "sources": context.sources,
                    "tags": context.tags,
                    "memories": memories,
                })).expect("dream prompt is serializable")
            }
        ])
    }
}

impl DreamInference for ApiDreamInference {
    fn infer(
        &self,
        context: &DreamContext,
        memories: &[MemoryEntry],
    ) -> Result<DreamInferenceOutput, MemoryError> {
        let completion = self
            .model
            .generate_for_operation(
                "dream_reconcile",
                &Self::messages(context, memories),
                &Overrides::default(),
            )
            .map_err(|error| MemoryError::InvalidInput { reason: error })?;
        let Completion::Text(text) = completion else {
            return Err(MemoryError::InvalidInput {
                reason: t("cli.memosDreamInference.toolCalls"),
            });
        };
        let value: Value =
            serde_json::from_str(text.trim()).map_err(|error| MemoryError::InvalidInput {
                reason: t_with_params(
                    "cli.memosDreamInference.invalidJson",
                    &[("error", &error.to_string())],
                ),
            })?;
        let summary = value["summary"]
            .as_str()
            .ok_or_else(|| MemoryError::InvalidInput {
                reason: t("cli.memosDreamInference.missingSummary"),
            })?;
        let enrichment = value["enrichment"]
            .as_str()
            .ok_or_else(|| MemoryError::InvalidInput {
                reason: t("cli.memosDreamInference.missingEnrichment"),
            })?;
        Ok(DreamInferenceOutput {
            summary: summary.to_owned(),
            enrichment: enrichment.to_owned(),
        })
    }
}
