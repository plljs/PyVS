//! Model context checkpoints are separate from the visible chat transcript.
use crate::session::MessageData;
use poem_protocol::Message;
use std::path::{Path, PathBuf};

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ModelContextCheckpoint {
    pub covered_message_id: String,
    #[serde(default)]
    pub summary_message_id: Option<String>,
    pub messages: Vec<Message>,
}

pub fn checkpoint_path(workspace: &Path, session_id: &str) -> PathBuf {
    poem_config::cache_migration::workspace_state_directory(&workspace)
        .join("sessions")
        .join(session_id)
        .join("model-context.json")
}

impl ModelContextCheckpoint {
    pub fn restore_history(
        &self,
        visible: &[MessageData],
        current_user_id: &str,
    ) -> Option<Vec<Message>> {
        if self.messages.is_empty() {
            return None;
        }
        let current_summary = visible
            .iter()
            .rev()
            .find(|message| message.status == "context_summary")
            .map(|message| message.id.clone());
        if current_summary != self.summary_message_id {
            return None;
        }
        let covered = visible
            .iter()
            .position(|message| message.id == self.covered_message_id)?;
        let tail = &visible[covered + 1..];
        // A later manual compaction or edited transcript is authoritative.
        if tail
            .iter()
            .any(|message| message.status == "context_summary")
        {
            return None;
        }
        let mut history = self.messages.clone();
        history.extend(
            tail.iter()
                .filter(|message| {
                    message.id != current_user_id
                        // Plugin-written messages are display-only; never replay them to the model.
                        && message.source.is_none()
                        && !matches!(message.status.as_str(), "command" | "pending" | "streaming")
                        && (!message.content.trim().is_empty()
                            || !message.content_blocks.is_empty())
                })
                .cloned()
                .map(Message::from),
        );
        Some(history)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or("model context checkpoint has no parent")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let temporary = parent.join(format!("model-context-{}.tmp", uuid::Uuid::new_v4()));
        std::fs::write(
            &temporary,
            serde_json::to_vec(self).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        std::fs::rename(&temporary, path).map_err(|error| error.to_string())
    }
}

pub fn load_checkpoint(path: &Path) -> Result<Option<ModelContextCheckpoint>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str, role: &str, content: &str) -> MessageData {
        serde_json::from_value(serde_json::json!({
            "id": id, "role": role, "content": content, "timestamp": 1,
            "status": "complete", "content_blocks": [], "process_items": [], "tool_uses": []
        }))
        .unwrap()
    }

    #[test]
    fn plugin_written_messages_are_never_replayed_to_the_model() {
        let checkpoint = ModelContextCheckpoint {
            covered_message_id: "covered".into(),
            summary_message_id: None,
            messages: vec![Message::text(poem_protocol::MessageRole::System, "summary")],
        };
        let mut plugin_note = row("note", "assistant", "Your order is cancelled");
        plugin_note.source = Some("some-plugin".into());
        let visible = vec![
            row("covered", "assistant", "old"),
            plugin_note,
            row("after", "assistant", "real model reply"),
            row("current", "user", "hello"),
        ];
        let history = checkpoint.restore_history(&visible, "current").unwrap();
        let text = history
            .iter()
            .map(|m| m.text_content())
            .collect::<Vec<_>>()
            .join("|");
        assert!(text.contains("real model reply"));
        assert!(
            !text.contains("order is cancelled"),
            "plugin text leaked into model history: {text}"
        );
    }

    #[test]
    fn checkpoint_survives_reload_without_reintroducing_visible_tool_history() {
        let directory = std::env::temp_dir().join(format!("poem-context-{}", uuid::Uuid::new_v4()));
        let path = directory.join("model-context.json");
        ModelContextCheckpoint {
            covered_message_id: "old-assistant".into(),
            summary_message_id: None,
            messages: vec![Message::text(
                poem_protocol::MessageRole::System,
                "compressed PCB work",
            )],
        }
        .save(&path)
        .unwrap();
        let checkpoint = load_checkpoint(&path).unwrap().unwrap();
        let visible = vec![
            row("old-assistant", "assistant", &"huge tool log ".repeat(2000)),
            row("current", "user", "continue"),
        ];
        let history = checkpoint.restore_history(&visible, "current").unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].text_content(), "compressed PCB work");
        assert!(visible[0].content.len() > 10000);
        let mut manually_compacted = visible;
        let mut summary = row("manual", "system", "new summary");
        summary.status = "context_summary".into();
        manually_compacted.insert(0, summary);
        assert!(
            checkpoint
                .restore_history(&manually_compacted, "current")
                .is_none()
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
