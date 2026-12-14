//! Local provenance survives lossy context transformations without retaining prompts.
use poem_protocol::{Message, MessageRole, SkillContextBinding};
use std::collections::BTreeMap;

pub(crate) fn dependencies(messages: &[Message]) -> Result<Vec<SkillContextBinding>, String> {
    let mut entries = BTreeMap::<String, SkillContextBinding>::new();
    let mut total = 0usize;
    for binding in messages.iter().flat_map(|message| &message.skill_context) {
        total += 1;
        if total > 1024
            || binding.schema_version != 1
            || binding.name.is_empty()
            || binding.name.len() > 512
            || binding.catalog_revision.is_empty()
            || binding.catalog_revision.len() > 512
        {
            return Err("Invalid or oversized Skill context provenance".into());
        }
        if let Some(previous) = entries.get(&binding.name) {
            if previous.catalog_revision != binding.catalog_revision {
                return Err("Conflicting Skill context source revisions".into());
            }
        } else {
            let mut dependency = binding.clone();
            dependency.expanded_content_revision = None;
            entries.insert(binding.name.clone(), dependency);
            if entries.len() > 128 {
                return Err("Skill context dependency limit exceeded".into());
            }
        }
    }
    Ok(entries.into_values().collect())
}

pub(crate) fn preserve(
    input: &[Message],
    mut output: Vec<Message>,
) -> Result<Vec<Message>, String> {
    let required = dependencies(input)?;
    for message in &mut output {
        let content = &message.content;
        for binding in &mut message.skill_context {
            if binding.expanded_content_revision.is_some()
                && !input.iter().any(|original| {
                    &original.content == content && original.skill_context.contains(binding)
                })
            {
                binding.expanded_content_revision = None;
            }
        }
    }
    let present = dependencies(&output)?;
    for dependency in &required {
        if present.iter().any(|binding| {
            binding.name == dependency.name
                && binding.catalog_revision != dependency.catalog_revision
        }) {
            return Err("Compaction changed Skill context source identity".into());
        }
    }
    let missing = required
        .into_iter()
        .filter(|dependency| {
            !present
                .iter()
                .any(|binding| binding.name == dependency.name)
        })
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut marker = Message::text(
            MessageRole::User,
            "Skill context dependencies remain subject to current authorization.",
        )
        .with_meta(true);
        marker.skill_context = missing;
        output.push(marker);
    }
    dependencies(&output)?;
    Ok(output)
}

/// Vec-returning public compactors keep invalid input intact. Query admission
/// rejects its invalid provenance; compaction never erases it into valid text.
pub(crate) fn transform(
    input: Vec<Message>,
    operation: impl FnOnce(Vec<Message>) -> Vec<Message>,
) -> Vec<Message> {
    if !crate::compact_references::relevant(&input) {
        return operation(input);
    }
    if dependencies(&input).is_err() {
        return input;
    }
    let Ok(mut output) = preserve(&input, operation(input.clone())) else {
        return input;
    };
    if crate::compact_references::preserve_local(&input, &mut output) {
        let reserved = crate::compact_references::pending_guidance_tokens(&output);
        if crate::compact::estimate_messages_tokens(&output).saturating_add(reserved)
            >= crate::compact::estimate_messages_tokens(&input)
        {
            return input;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bound(name: &str) -> Message {
        let mut message = Message::text(MessageRole::User, "private Skill prompt").with_meta(true);
        message.skill_context.push(SkillContextBinding {
            schema_version: 1,
            name: name.into(),
            catalog_revision: "catalog-v1".into(),
            expanded_content_revision: Some("body-v1".into()),
        });
        message
    }
    #[test]
    fn compact_dependencies_are_bounded_conflict_checked_and_do_not_restore_prompts() {
        let input = vec![bound("example"), bound("example")];
        let output = preserve(&input, vec![Message::text(MessageRole::User, "summary")]).unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[1].skill_context.len(), 1);
        assert!(output[1].is_meta);
        assert!(
            output[1].skill_context[0]
                .expanded_content_revision
                .is_none()
        );
        assert!(
            !output
                .iter()
                .any(|message| message.text_content().contains("private Skill prompt"))
        );
        assert_eq!(preserve(&input, output.clone()).unwrap(), output);
        let mut conflict = bound("example");
        conflict.skill_context[0].catalog_revision = "another".into();
        assert!(dependencies(&[input[0].clone(), conflict]).is_err());
        assert!(
            dependencies(
                &(0..129)
                    .map(|index| bound(&format!("skill-{index}")))
                    .collect::<Vec<_>>()
            )
            .is_err()
        );
        let mut changed = input[0].clone();
        changed.content = Message::text(MessageRole::User, "changed").content;
        assert!(
            preserve(&input, vec![changed]).unwrap()[0].skill_context[0]
                .expanded_content_revision
                .is_none()
        );
    }
    #[test]
    fn model_summary_reactive_and_staged_compaction_preserve_dependencies() {
        let input = vec![
            bound("example"),
            Message::text(MessageRole::Assistant, "reply"),
            Message::text(MessageRole::User, "recent"),
        ];
        let summary = crate::compact_summarize::apply_model_compact_messages(
            input.clone(),
            1,
            "summary text",
            None,
        )
        .unwrap();
        assert_eq!(
            dependencies(&summary).unwrap(),
            dependencies(&input).unwrap()
        );
        let reactive = crate::compact::reactive_compact(input.clone(), usize::MAX);
        assert_eq!(
            dependencies(&reactive).unwrap(),
            dependencies(&input).unwrap()
        );
        for level in [
            crate::staged_compaction::OptimizationLevel::Mask,
            crate::staged_compaction::OptimizationLevel::Prune,
            crate::staged_compaction::OptimizationLevel::Aggressive,
            crate::staged_compaction::OptimizationLevel::Compact,
        ] {
            let output =
                crate::staged_compaction::StagedCompactor::new(100).compact(input.clone(), level);
            assert_eq!(
                dependencies(&output).unwrap(),
                dependencies(&input).unwrap()
            );
        }
    }
    #[test]
    fn revoked_context_never_reaches_summary_runtime() {
        struct Deny;
        impl crate::real_loop::QueryContextAuthority for Deny {
            fn validate(&self, _: &[Message]) -> Result<(), crate::CoreError> {
                Err(crate::CoreError::InvalidRequest {
                    reason: "source revoked".into(),
                })
            }
        }
        struct Never;
        impl crate::CompactSummarizeRuntime for Never {
            fn create_provider(
                &self,
                _: &str,
            ) -> Result<poem_api::provider::RealModelProvider, String> {
                panic!("revoked context must not reach summary provider")
            }
            fn summarize_text(
                &self,
                _: &poem_protocol::SessionId,
                _: &str,
                _: &str,
                _: Option<&str>,
            ) -> Result<String, String> {
                panic!("revoked context must not reach summary runtime")
            }
        }
        let input = vec![
            bound("example"),
            Message::text(MessageRole::Assistant, "reply"),
            Message::text(MessageRole::User, "recent"),
        ];
        let compactor =
            crate::compact::ContextCompactor::new(1, 1, crate::compact::CompactStrategy::Summarize)
                .with_query_context_authority(std::sync::Arc::new(Deny))
                .with_summarize_runtime(
                    std::sync::Arc::new(Never),
                    poem_protocol::SessionId::new("summary-denial").unwrap(),
                    "mock".into(),
                );
        assert_eq!(compactor.compact(input.clone()), input);
    }
}
