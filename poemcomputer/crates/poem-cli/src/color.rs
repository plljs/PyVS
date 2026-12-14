use crate::{CliContext, CliError};
use poem_i18n::t_with_params;

const VALID_COLORS: &[&str] = &[
    "red", "blue", "green", "yellow", "purple", "orange", "pink", "cyan",
];
const RESET_ALIASES: &[&str] = &["default", "reset", "none", "gray", "grey"];

/// 渲染 color 命令输出。
///
/// 旧 TS `/color` 为当前 session 写入 `agent-color` transcript 元数据，并同步 AppState。
/// Rust 迁移阶段复用 `/rename` 的当前 transcript/sessionId 注入边界，成功时真实追加 TS JSONL
/// 元数据；缺少当前会话路径时仍 fail-closed。
pub fn render_color(context: &mut CliContext, name: Option<&str>) -> Result<String, CliError> {
    if crate::rename::is_teammate_context(context) {
        return Ok(
            "Cannot set color: This session is a swarm teammate. Teammate colors are assigned by the team leader."
                .to_string(),
        );
    }
    match name.map(str::trim).filter(|value| !value.is_empty()) {
        Some(color_name) => {
            let color_name = color_name.to_lowercase();
            let is_reset = RESET_ALIASES.contains(&color_name.as_str());
            if !VALID_COLORS.contains(&color_name.as_str()) && !is_reset {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.colorNotSupported",
                        &[
                            ("colorName", &color_name),
                            ("available", &VALID_COLORS.join(", ")),
                        ],
                    ),
                });
            }
            let transcript_path = crate::rename::current_transcript_path(context)?;
            let session_id = crate::rename::current_session_id(context, &transcript_path)?;
            let persisted_color = if is_reset {
                "default"
            } else {
                color_name.as_str()
            };
            crate::rename::append_legacy_metadata_entry(
                &transcript_path,
                serde_json::json!({
                    "type": "agent-color",
                    "agentColor": persisted_color,
                    "sessionId": session_id,
                }),
            )?;
            if is_reset {
                context.config.remove("color");
                Ok(format!(
                    "messages.sessionColorReset\nconfig_persisted=true\ntranscript_path={}\nagentColor=default",
                    transcript_path.display()
                ))
            } else {
                context
                    .config
                    .insert("color".to_string(), color_name.clone());
                Ok(format!(
                    "Session color set to: {color_name}\nconfig_persisted=true\ntranscript_path={}\nagentColor={color_name}",
                    transcript_path.display()
                ))
            }
        }
        None => {
            let _ = context;
            Ok(format!(
                "Please provide a color. Available colors: {}, default",
                VALID_COLORS.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;

    #[test]
    fn color_no_arg_lists_ts_agent_colors() {
        let mut context = CliContext::snapshot();
        let message = render_color(&mut context, None).unwrap();

        assert_eq!(
            message,
            "Please provide a color. Available colors: red, blue, green, yellow, purple, orange, pink, cyan, default"
        );
        assert!(!message.contains("color: default"));
    }

    #[test]
    fn color_appends_agent_color_metadata_like_ts_save_agent_color() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-color-set-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let transcript_path = root.join("session.jsonl");
        std::fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );

        let output = render_color(&mut context, Some("Purple")).unwrap();

        assert!(output.contains("Session color set to: purple"));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("color").map(String::as_str),
            Some("purple")
        );
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["type"], "agent-color");
        assert_eq!(rows[1]["agentColor"], "purple");
        assert_eq!(rows[1]["sessionId"], "11111111-1111-4111-8111-111111111111");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn color_reset_appends_default_sentinel_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-color-reset-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let transcript_path = root.join("session.jsonl");
        let mut context = CliContext::snapshot();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context.config.insert(
            "currentSessionId".to_string(),
            "22222222-2222-4222-8222-222222222222".to_string(),
        );
        context
            .config
            .insert("color".to_string(), "cyan".to_string());

        let output = render_color(&mut context, Some("gray")).unwrap();

        assert!(output.contains("messages.sessionColorReset"));
        assert_eq!(context.config.get("color"), None);
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["type"], "agent-color");
        assert_eq!(rows[0]["agentColor"], "default");
        assert_eq!(rows[0]["sessionId"], "22222222-2222-4222-8222-222222222222");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn color_teammate_guard_matches_ts_without_writing_metadata() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-color-teammate-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let transcript_path = root.join("session.jsonl");
        let mut context = CliContext::snapshot();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context
            .config
            .insert("teammate.agentId".to_string(), "agent-1".to_string());
        context
            .config
            .insert("teammate.teamName".to_string(), "team-a".to_string());

        let output = render_color(&mut context, Some("blue")).unwrap();

        assert!(output.contains("Cannot set color"));
        assert!(!transcript_path.exists());
        assert_eq!(context.config.get("color"), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn color_teammate_guard_runs_before_no_arg_prompt_like_ts() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("teammate.agentId".to_string(), "agent-1".to_string());
        context
            .config
            .insert("teammate.teamName".to_string(), "team-a".to_string());
        let output = render_color(&mut context, None).unwrap();
        assert!(output.contains("Cannot set color"));
        assert!(!output.contains("Please provide a color"));
    }

    #[test]
    fn color_does_not_mutate_snapshot_when_transcript_missing() {
        let mut context = CliContext::snapshot();
        let error = render_color(&mut context, Some("blue")).unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
        assert_eq!(context.config.get("color"), None);
    }

    #[test]
    fn color_rejects_invalid() {
        let mut context = CliContext::snapshot();
        assert!(render_color(&mut context, Some("neon")).is_err());
    }
}
