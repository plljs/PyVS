//! 标签管理命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

const CURRENT_TRANSCRIPT_PATH_KEYS: &[&str] = &[
    "currentTranscriptPath",
    "current_session_transcript_path",
    "transcriptPath",
];

const CURRENT_SESSION_ID_KEYS: &[&str] = &["currentSessionId", "current_session_id", "sessionId"];

/// 渲染标签帮助。
pub fn render_tag_help() -> String {
    [
        "Usage: /tag <tag-name>",
        "",
        "Toggle a searchable tag on the current session.",
        "TS registers this slash command only when USER_TYPE=ant.",
        "Run the same command again in the TS UI to remove the tag after confirmation.",
        "Rust CLI exposes a compatibility entry and can append/replace a tag when current session runtime state is injected.",
        "Tags are displayed after the branch name in /resume and can be searched with /.",
    ]
    .join("\n")
}

/// 渲染标签设置命令输出。
///
/// 旧 TS `/tag <tag-name>` 调用 `saveTag(sessionId, tag, fullPath)`，向当前 transcript
/// 追加 `{ type: "tag", tag, sessionId }`。Rust 只有在上层注入当前 sessionId 和
/// transcript 路径时执行同样写入；缺失当前会话状态时 fail-closed。
pub fn render_tag_set(context: &CliContext, name: &str) -> Result<String, CliError> {
    let tag = sanitize_tag(name);
    if tag.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.tag.nameEmpty"),
        });
    }
    let transcript_path = current_transcript_path(context)?;
    let session_id = current_session_id(context, &transcript_path)?;
    let current = latest_tag_for_session(&transcript_path, &session_id)?;
    if current.as_deref() == Some(tag.as_str()) {
        return Err(CliError::Config {
            reason: format!(
                "tag remove requires the TS confirmation dialog; Rust CLI will not remove existing tag #{tag} without ConfirmRemoveTag runtime"
            ),
        });
    }
    append_tag_entry(&transcript_path, &session_id, &tag)?;
    Ok(format!(
        "tag: set\nlegacy_gate=USER_TYPE=ant\nruntime=compat-jsonl\nsessionId={session_id}\ntag={tag}\npath={}",
        transcript_path.display()
    ))
}

/// 兼容旧测试/旧调用名：`/tag create <name>` 也执行真实 tag 设置。
pub fn render_tag_create(context: &CliContext, name: &str) -> Result<String, CliError> {
    render_tag_set(context, name)
}

/// 无参数时旧 TS 显示帮助，不返回伪 tag 列表。
pub fn render_tag_list(_context: &CliContext) -> Result<String, CliError> {
    Ok(render_tag_help())
}

fn sanitize_tag(value: &str) -> String {
    let normalized = value.nfkc().collect::<String>();
    normalized
        .chars()
        .filter(|ch| !matches!(*ch, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{E000}'..='\u{F8FF}'))
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn current_transcript_path(context: &CliContext) -> Result<PathBuf, CliError> {
    CURRENT_TRANSCRIPT_PATH_KEYS
        .iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| Path::new(trimmed).to_path_buf())
            })
        })
        .ok_or_else(|| CliError::Config {
            reason: t("cli.tag.transcriptPathRequired"),
        })
}

fn current_session_id(context: &CliContext, transcript_path: &Path) -> Result<String, CliError> {
    if let Some(id) = CURRENT_SESSION_ID_KEYS.iter().find_map(|key| {
        context.config.get(*key).and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
    }) {
        return Ok(id);
    }
    infer_session_id_from_transcript(transcript_path)
}

fn infer_session_id_from_transcript(path: &Path) -> Result<String, CliError> {
    let text = fs::read_to_string(path).map_err(|error| CliError::Config {
        reason: t_with_params(
            "tag.readCurrentTranscriptFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = serde_json::from_str::<Value>(trimmed).map_err(|error| CliError::Config {
            reason: t_with_params(
                "tag.parseCurrentTranscriptFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        if let Some(session_id) = value.get("sessionId").and_then(Value::as_str) {
            return Ok(session_id.to_string());
        }
    }
    Err(CliError::Config {
        reason: t("tag.currentTranscriptMissingSessionId"),
    })
}

fn latest_tag_for_session(path: &Path, session_id: &str) -> Result<Option<String>, CliError> {
    let Ok(text) = fs::read_to_string(path) else {
        return Ok(None);
    };
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = serde_json::from_str::<Value>(trimmed).map_err(|error| CliError::Config {
            reason: t_with_params(
                "tag.parseCurrentTranscriptFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        if value.get("type").and_then(Value::as_str) == Some("tag")
            && value.get("sessionId").and_then(Value::as_str) == Some(session_id)
        {
            return Ok(value
                .get("tag")
                .and_then(Value::as_str)
                .map(ToString::to_string));
        }
    }
    Ok(None)
}

fn append_tag_entry(path: &Path, session_id: &str, tag: &str) -> Result<(), CliError> {
    poem_session::enqueue_and_flush_jsonl_value(
        path,
        &serde_json::json!({
            "type": "tag",
            "tag": tag,
            "sessionId": session_id,
        }),
    )
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "tag.appendTagMetadataFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_context(name: &str) -> CliContext {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-tag-{name}-{nonce}")))
    }

    #[test]
    fn tag_no_args_renders_help_not_fake_empty_list() {
        let context = CliContext::snapshot();
        let result = render_tag_list(&context).unwrap();
        assert!(result.contains("Usage: /tag <tag-name>"));
        assert!(!result.contains("tags: unavailable"));
    }

    #[test]
    fn tag_set_requires_active_session_runtime_state() {
        let context = CliContext::snapshot();
        let error = render_tag_set(&context, "important").unwrap_err();
        assert!(error.to_string().contains("current transcript path"));
        assert!(error.to_string().contains("will not fabricate"));
    }

    #[test]
    fn tag_set_appends_legacy_jsonl_tag_entry_like_ts_save_tag() {
        let mut context = temp_context("append");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::create_dir_all(context.workspace_root.as_path()).unwrap();
        fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );

        let output = render_tag_set(&context, "  bugfix  ").unwrap();

        assert!(output.contains("tag: set"));
        assert!(output.contains("tag=bugfix"));
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["type"], "tag");
        assert_eq!(rows[1]["tag"], "bugfix");
        assert_eq!(rows[1]["sessionId"], "11111111-1111-4111-8111-111111111111");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tag_set_uses_injected_session_id_for_empty_transcript_like_ts_get_session_id() {
        let mut context = temp_context("injected");
        fs::create_dir_all(context.workspace_root.as_path()).unwrap();
        let transcript_path = context.workspace_root.join("empty.jsonl");
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context.config.insert(
            "currentSessionId".to_string(),
            "22222222-2222-4222-8222-222222222222".to_string(),
        );

        render_tag_set(&context, "wip").unwrap();

        let row = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .next()
            .unwrap();
        assert_eq!(row["type"], "tag");
        assert_eq!(row["tag"], "wip");
        assert_eq!(row["sessionId"], "22222222-2222-4222-8222-222222222222");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tag_same_value_fails_closed_for_missing_confirm_dialog() {
        let mut context = temp_context("same");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::create_dir_all(context.workspace_root.as_path()).unwrap();
        fs::write(
            &transcript_path,
            r#"{"type":"tag","sessionId":"33333333-3333-4333-8333-333333333333","tag":"bugfix"}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context.config.insert(
            "currentSessionId".to_string(),
            "33333333-3333-4333-8333-333333333333".to_string(),
        );

        let error = render_tag_set(&context, "bugfix").unwrap_err();

        assert!(error.to_string().contains("ConfirmRemoveTag"));
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tag_set_treats_empty_tail_tag_as_cleared_like_ts_remove() {
        let mut context = temp_context("cleared");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::create_dir_all(context.workspace_root.as_path()).unwrap();
        fs::write(
            &transcript_path,
            r#"{"type":"tag","sessionId":"44444444-4444-4444-8444-444444444444","tag":"bugfix"}
{"type":"tag","sessionId":"44444444-4444-4444-8444-444444444444","tag":""}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context.config.insert(
            "currentSessionId".to_string(),
            "44444444-4444-4444-8444-444444444444".to_string(),
        );

        let output = render_tag_set(&context, "bugfix").unwrap();

        assert!(output.contains("legacy_gate=USER_TYPE=ant"));
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["type"], "tag");
        assert_eq!(rows[2]["tag"], "bugfix");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tag_set_sanitizes_unicode_like_ts_recursive_sanitize() {
        let mut context = temp_context("sanitize");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::create_dir_all(context.workspace_root.as_path()).unwrap();
        fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"55555555-5555-4555-8555-555555555555","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );

        render_tag_set(&context, "e\u{0301}\u{200B}xample").unwrap();

        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows[1]["tag"], "éxample");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }
}
