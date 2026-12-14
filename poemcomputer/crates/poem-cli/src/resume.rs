//! 恢复会话命令。

use crate::{CliContext, CliError, session};

/// 渲染恢复会话命令输出。
///
/// `context` 是 CLI 上下文；`session_id` 是会话 ID、TS UUID、显式 JSONL 路径或
/// 旧 custom title。该入口复用 workspace/TS JSONL 恢复逻辑，避免和
/// `session resume`/顶层 `resume` 行为分裂。
pub fn render_resume(context: &CliContext, session_id: &str) -> Result<String, CliError> {
    session::render_workspace_session_resume(context, session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
    use poem_session::{FileSessionStore, SessionStore, Transcript};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_context() -> CliContext {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-resume-{nonce}")))
    }

    #[test]
    fn resume_rejects_empty() {
        let context = CliContext::snapshot();
        assert!(render_resume(&context, "").is_err());
    }

    #[test]
    fn resume_rejects_nonexistent() {
        let context = CliContext::snapshot();
        assert!(render_resume(&context, "nonexistent").is_err());
    }

    #[test]
    fn resume_accepts_existing() {
        let context = temp_context();
        let session_id = SessionId::new("session-001").unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
                .join("sessions"),
        );
        let transcript = Transcript::from_query_events(&[
            QueryEvent::Started {
                session_id: session_id.clone(),
            },
            QueryEvent::Message {
                message: Message::text(MessageRole::Assistant, "ok"),
            },
            QueryEvent::Finished {
                session_id: session_id.clone(),
            },
        ]);
        store.save_transcript(&session_id, &transcript).unwrap();

        let result = render_resume(&context, "session-001").unwrap();
        assert!(result.contains("resume: session-001"));
        assert!(result.contains("restored_messages=1"));
        assert!(result.contains("transcript="));
    }
    #[test]
    fn resume_preserves_repeated_and_same_prefix_messages() {
        let context = temp_context();
        let id = SessionId::new("repeat-history").unwrap();
        let prefix = "x".repeat(220);
        let messages = vec![
            Message::text(MessageRole::User, "retry"),
            Message::text(MessageRole::Assistant, format!("{prefix} first")),
            Message::text(MessageRole::User, "retry"),
            Message::text(MessageRole::Assistant, format!("{prefix} second")),
        ];
        let store = FileSessionStore::new(context.workspace_root.join(".poemai/sessions"));
        store
            .save_transcript(&id, &Transcript::from_messages(&messages).unwrap())
            .unwrap();
        let restored = session::restore_workspace_session(&context, id.as_str()).unwrap();
        assert_eq!(restored.messages, messages);
        std::fs::remove_dir_all(context.workspace_root).unwrap();
    }
}
