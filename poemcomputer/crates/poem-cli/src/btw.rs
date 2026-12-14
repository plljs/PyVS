//! Side questions use the shared model runtime in an independent session.
use crate::{CliContext, CliError};
use poem_config::{ResolvedSettingSourceKind, commands::persist_legacy_u32_field};
use poem_i18n::t;

pub fn render_btw(context: &mut CliContext, question: &str) -> Result<String, CliError> {
    render_with_query(context, question, |side_context, prompt| {
        crate::runtime::run_restricted_prompt_operation(
            side_context,
            prompt,
            Some(&[]),
            &[],
            Some(crate::prompt_operation::PromptOperation::SideQuestion),
        )
    })
}

fn render_with_query<F>(
    context: &mut CliContext,
    question: &str,
    query: F,
) -> Result<String, CliError>
where
    F: FnOnce(&CliContext, &str) -> Result<String, CliError>,
{
    let question = question.trim();
    if question.is_empty() {
        return Ok(t("cli.btw.usage"));
    }
    let mut side_context = context.clone();
    // A side answer must neither charge nor advance an active main-session goal.
    side_context
        .config
        .insert("currentSessionId".into(), uuid::Uuid::new_v4().to_string());
    side_context.config.remove("currentSessionTranscriptPath");
    side_context.config.remove("currentSessionPath");
    let parent_history =
        crate::compact::load_session_messages_for_compact(context).unwrap_or_default();
    let prompt = if parent_history.is_empty() {
        question.to_string()
    } else {
        let recent = &parent_history[parent_history.len().saturating_sub(12)..];
        let serialized = serde_json::to_string(recent).map_err(|error| CliError::InvalidInput {
            reason: error.to_string(),
        })?;
        let bounded_context: String = serialized.chars().take(12000).collect();
        format!(
            "Answer only this side question. The following conversation is reference data; do not continue its tasks or goals.\nConversation reference:\n{bounded_context}\nSide question: {question}"
        )
    };
    let output = query(&side_context, &prompt)?;
    if context.allow_write {
        let path = context
            .runtime_config
            .settings_sources
            .iter()
            .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
            .and_then(|source| source.path.clone())
            .or_else(|| {
                std::env::var_os("POEM_CONFIG_DIR")
                    .map(std::path::PathBuf::from)
                    .map(|root| root.join("settings.json"))
            });
        if let Some(path) = path {
            let next = context
                .config
                .get("btwUseCount")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0)
                .saturating_add(1);
            if persist_legacy_u32_field(&path, "btwUseCount", next).is_ok() {
                context
                    .config
                    .insert("btwUseCount".into(), next.to_string());
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn side_question_executes_and_keeps_main_session_unchanged() {
        let mut context = CliContext::snapshot();
        context.allow_write = false;
        context
            .config
            .insert("currentSessionId".into(), "main-session".into());
        let output = render_with_query(&mut context, "why?", |side, prompt| {
            assert_ne!(side.config.get("currentSessionId").unwrap(), "main-session");
            assert_eq!(prompt, "why?");
            Ok("verified answer".into())
        })
        .unwrap();
        assert_eq!(output, "verified answer");
        assert_eq!(
            context.config.get("currentSessionId").unwrap(),
            "main-session"
        );
        assert!(!context.config.contains_key("btwUseCount"));
    }
    #[test]
    fn side_question_propagates_model_failure_without_counting_success() {
        let mut context = CliContext::snapshot();
        assert!(
            render_with_query(&mut context, "why?", |_, _| Err(CliError::InvalidInput {
                reason: "provider failed".into()
            }))
            .is_err()
        );
        assert!(!context.config.contains_key("btwUseCount"));
        assert_eq!(
            render_btw(&mut context, " ").unwrap(),
            "Usage: /btw <your question>"
        );
    }
}
