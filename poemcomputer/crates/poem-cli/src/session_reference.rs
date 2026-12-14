//! Shared CLI/GUI explicit local conversation references.
use crate::{CliContext, CliError};
use poem_i18n::t_with_params;
use poem_session::{SessionStore, Transcript};

pub fn read_reference(context: &CliContext, link: &str) -> Result<String, CliError> {
    let fail = |reason: String| CliError::Config {
        reason: t_with_params(
            "cli.sessionReference.failed",
            &[("reason", reason.as_str())],
        ),
    };
    let (id, workspace) =
        poem_session::session_url::parse_local_session_link(link).map_err(fail)?;
    let mut roots = vec![context.workspace_root.clone()];
    roots.extend(
        context
            .additional_working_dirs
            .iter()
            .map(std::path::PathBuf::from),
    );
    let guard = poem_permission::PathGuard::new(roots).map_err(|e| fail(e.to_string()))?;
    guard
        .guard_resolve(&workspace)
        .map_err(|e| fail(e.to_string()))?;
    let root = poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions");
    let session_id = poem_protocol::SessionId::new(&id).map_err(|e| fail(e.to_string()))?;
    let raw = poem_session::FileSessionStore::new(root)
        .load_transcript_text(&session_id)
        .map_err(|e| fail(e.to_string()))?;
    let transcript = Transcript::decode_text(&raw).map_err(|e| fail(e.to_string()))?;
    let messages = transcript
        .restored_messages()
        .map_err(|e| fail(e.to_string()))?;
    let mut output = format!("# Conversation {id}\n\n");
    for message in messages.iter().filter(|m| !m.is_meta) {
        output.push_str(&format!(
            "## {:?}\n\n{}\n\n",
            message.role,
            message.text_content()
        ));
        for block in &message.content {
            match block {
                poem_protocol::ContentBlock::ToolUse {
                    name, input_json, ..
                } => output.push_str(&format!("Tool {name}: {input_json}\n")),
                poem_protocol::ContentBlock::ToolResult { content, .. } => {
                    output.push_str(&format!("Result: {content}\n"))
                }
                _ => {}
            }
        }
        if output.len() > 65536 {
            output = output.chars().take(32768).collect();
            output
                .push_str("\n[Reference truncated; open original conversation for full history]\n");
            break;
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_reference_reads_history_and_rejects_external_workspace() {
        let mut context = CliContext::snapshot();
        let root = std::env::temp_dir().join(format!("poem-reference-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        context.workspace_root = root.clone();
        let id = poem_protocol::SessionId::generated();
        let store = poem_session::FileSessionStore::new(root.join(".poemai/sessions"));
        store
            .save_transcript(
                &id,
                &Transcript::from_messages(&[poem_protocol::Message::text(
                    poem_protocol::MessageRole::User,
                    "remember my project",
                )])
                .unwrap(),
            )
            .unwrap();
        let link = poem_session::session_url::build_local_session_link(
            id.as_str(),
            root.to_str().unwrap(),
        )
        .unwrap();
        assert!(
            read_reference(&context, &link)
                .unwrap()
                .contains("remember my project")
        );
        let foreign = poem_session::session_url::build_local_session_link(
            id.as_str(),
            std::env::temp_dir().to_str().unwrap(),
        )
        .unwrap();
        assert!(read_reference(&context, &foreign).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
