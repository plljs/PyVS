use crate::{CliContext, CliError};
use poem_protocol::SessionId;
use uuid::Uuid;

/// 对 `CliContext` 应用与 TS `clearConversation` / TUI `clear_conversation_for_idle_return`
/// 对齐的**进程内**状态重置（不含 SessionEnd/SessionStart hooks、不写 JSONL）。
pub fn apply_clear_conversation(context: &mut CliContext) {
    let previous_session = context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .cloned()
        .or_else(|| context.sessions.last().cloned());

    if let Some(ref id) = previous_session {
        if let Ok(session_id) = SessionId::new(id) {
            if let Ok(mut cache) = context.plan_slug_cache.lock() {
                cache.clear(&session_id);
            }
        }
    }
    if let Ok(mut cache) = context.plan_slug_cache.lock() {
        cache.clear_all();
    }

    context.tool_read_file_state = poem_tools::ToolReadFileState::new();
    context.additional_working_dirs.clear();
    context.additional_read_dirs.clear();
    context.brief_meta_messages.clear();
    *context
        .skill_listing_state
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = crate::command::SkillListingRuntimeState::default();

    let new_id = Uuid::new_v4().to_string();
    context.sessions = vec![new_id.clone()];
    context
        .config
        .insert("currentSessionId".to_string(), new_id.clone());
    context.config.insert("sessionId".to_string(), new_id);
}

/// 渲染 clear 命令输出。
///
/// 旧版 `/clear` 运行 `clearConversation(context)`（hooks、AppState、transcript pointer）。
/// 非交互 CLI 重置 `CliContext` 中可对齐的会话态；**不**伪造 hooks 已执行或 JSONL 已截断。
pub fn render_clear(context: &mut CliContext) -> Result<String, CliError> {
    let previous = context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .cloned()
        .or_else(|| context.sessions.last().cloned());
    apply_clear_conversation(context);
    let new_session = context
        .config
        .get("currentSessionId")
        .cloned()
        .unwrap_or_default();
    Ok(format!(
        "PoemAI clear: conversation state reset (CLI context)\n\
         TS equivalent: clearConversation; hooks/readFileState/AppState/transcript pointer require interactive TUI or REPL\n\
         previous_session_id={previous}\n\
         new_session_id={new_session}\n\
         tool_read_file_state=cleared\n\
         plan_slug_cache=cleared\n\
         additional_dirs=cleared\n\
         note=non-interactive CLI does not run SessionEnd/SessionStart hooks or delete JSONL transcripts",
        previous = previous.as_deref().unwrap_or("<none>")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_resets_session_and_tool_state_without_fail_closed() {
        let mut context = CliContext::snapshot();
        context.sessions = vec!["old-session".to_string()];
        context
            .config
            .insert("currentSessionId".to_string(), "old-session".to_string());
        context
            .additional_working_dirs
            .push("/tmp/extra".to_string());

        let output = render_clear(&mut context).unwrap();
        assert!(output.contains("PoemAI clear:"));
        assert!(output.contains("previous_session_id=old-session"));
        assert!(output.contains("new_session_id="));
        assert!(!output.contains("clear: fail-closed"));
        assert_ne!(
            context.config.get("currentSessionId").map(String::as_str),
            Some("old-session")
        );
        assert!(context.additional_working_dirs.is_empty());
    }
}
