use crate::command::AgentCapabilityPolicy;
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole, SessionId, ToolResultContentBlock};
use poem_session::{
    FileSessionStore, LegacyProjectSessionStore, LegacyResumeMetadata, LegacySessionMode,
    LegacyWorktreeState, SessionBundleEnvelope, SessionStore, Transcript, WordSlugGenerator,
    atomic_write_text, import_bundle_atomically, metadata_from_bundle, parse_session_identifier,
};
use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 渲染旧版 `/session` 远程 session 信息。
///
/// TS `/session` 读取 AppState.remoteSessionUrl 并显示 QR code；它不是本地 transcript
/// 列表命令。Rust 迁移阶段只报告可验证的远程 URL 状态，不把它重定向成 `/resume` 或
/// 本地会话列表。
pub fn render_remote_session_info(
    context: &CliContext,
    session_ingress_url: Option<&str>,
) -> Result<String, CliError> {
    let remote_url = session_ingress_url
        .or_else(|| config_non_empty(context, "remoteSessionUrl"))
        .or_else(|| config_non_empty(context, "SESSION_INGRESS_URL"))
        .or_else(|| config_non_empty(context, "sessionIngressUrl"));
    let Some(remote_url) = remote_url else {
        return Err(CliError::Config {
            reason: "session: fail-closed\nreason=Not in remote mode. Start with `poem --remote` to use this command.\nlegacy_ts=commands/session/session.tsx reads AppState.remoteSessionUrl; Rust CLI will not reinterpret `/session` as local transcript list".to_string(),
        });
    };
    Ok(format!(
        "session: remote\nremote_session_url={remote_url}\nqr_code=not-rendered\nreason=Rust CLI exposes the TS remote session URL, but the React/Ink QR panel has not been migrated"
    ))
}

fn config_non_empty<'a>(context: &'a CliContext, key: &str) -> Option<&'a str> {
    context.config.get(key).and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    })
}

/// 渲染会话列表。
///
/// `sessions` 是会话 ID；返回值是稳定文本。
pub fn render_session_list(sessions: &[String]) -> String {
    if sessions.is_empty() {
        return "session: <empty>".to_string();
    }
    sessions
        .iter()
        .map(|session| format!("session: {session}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染 workspace 会话列表。
///
/// `context` 是 CLI 运行上下文；返回值只来自真实 `.poemai/sessions`。
/// 不能回退到 `context.sessions`，因为那通常是测试/启动快照，不是旧版可恢复会话列表。
pub fn render_workspace_session_list(context: &CliContext) -> Result<String, CliError> {
    let store = session_store(context);
    let ids = store.list_sessions().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.session.readListFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if id.starts_with("subagent-") {
            continue;
        }
        let session_id = SessionId::new(&id).map_err(|e| CliError::Config {
            reason: e.to_string(),
        })?;
        let metadata = store.load_metadata(&session_id).ok();
        let messages = store
            .load_transcript(&session_id)
            .and_then(|transcript| transcript.restored_messages());
        let (title, count, warning) = match messages {
            Ok(messages) => {
                let title = metadata
                    .as_ref()
                    .and_then(|m| m.title.clone())
                    .unwrap_or_else(|| {
                        messages
                            .iter()
                            .find(|m| m.role == MessageRole::User)
                            .and_then(|m| {
                                m.content.iter().find_map(|block| match block {
                                    ContentBlock::Text { text, .. } => Some(text.clone()),
                                    _ => None,
                                })
                            })
                            .unwrap_or_else(|| t("cli.session.untitled"))
                    });
                (title, messages.len(), String::new())
            }
            Err(error) => (
                metadata
                    .as_ref()
                    .and_then(|m| m.title.clone())
                    .unwrap_or_else(|| t("cli.session.unreadable")),
                0,
                t_with_params(
                    "cli.session.readFailedSuffix",
                    &[("error", &error.to_string())],
                ),
            ),
        };
        let modified = fs::metadata(store.transcript_path(&session_id))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let timestamp = metadata.as_ref().map(|m| m.updated_at).unwrap_or(modified);
        seen.insert(id.clone());
        rows.push((timestamp, id, title, count, warning));
    }
    let legacy = legacy_project_store(context)
        .list_same_repo_lite_logs(&context.workspace_root, &[], None)
        .map_err(|e| CliError::Config {
            reason: t_with_params(
                "cli.session.readLegacyListFailed",
                &[("error", &e.to_string())],
            ),
        })?;
    for item in legacy {
        if !item.is_sidechain && seen.insert(item.session_id.as_str().to_string()) {
            let timestamp = item
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            rows.push((
                timestamp,
                item.session_id.as_str().into(),
                item.custom_title.unwrap_or(item.first_prompt),
                0,
                t("cli.session.legacyRecordSuffix"),
            ));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut output = format!(
        "工作区：{}\n可恢复会话：{}",
        resume_display_path(&context.workspace_root.to_string_lossy()),
        rows.len()
    );
    if rows.is_empty() {
        output.push_str("\nsession: <empty>");
    }
    for (timestamp, id, title, count, warning) in rows {
        let title = title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect::<String>();
        let time = chrono::DateTime::from_timestamp(timestamp as i64, 0)
            .map(|time| {
                time.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| t("cli.session.timeUnknown"));
        output.push_str(&format!("\n\n会话 ID：{id}\n  标题：{title}\n  更新时间：{time}\n  消息数：{count}{warning}\n  恢复命令：poem-cli resume {id}"));
    }
    output.push_str(&format!("\n\n{}", t("cli.session.resumeHint")));
    Ok(output)
}

/// 渲染恢复会话结果。
///
/// `sessions` 是可恢复会话；`id` 是目标 ID。
pub fn render_session_resume(sessions: &[String], id: &str) -> Result<String, CliError> {
    if sessions.iter().any(|session| session == id) {
        Ok(format!("resume: {id}"))
    } else {
        Err(CliError::Config {
            reason: t_with_params("cli.sessionNotFound", &[("id", id)]),
        })
    }
}

/// 渲染 workspace 会话恢复摘要。
///
/// `context` 是 CLI 运行上下文；`id` 是待恢复会话 ID。
/// 返回值包含 transcript 恢复摘要，不会连接模型或执行工具。
pub fn render_workspace_session_resume(context: &CliContext, id: &str) -> Result<String, CliError> {
    let restored = restore_workspace_session(context, id)?;
    let mut output = format!(
        "resume: {}\nsummary={}\nrestored_messages={}\ntranscript={}",
        restored.session_id.as_str(),
        restored.summary,
        restored.messages.len(),
        restored.transcript_path.to_string_lossy()
    );
    if let Some(metadata) = &restored.metadata {
        output.push_str(&render_legacy_resume_metadata(metadata));
    }
    if let Some(leaf_uuid) = &restored.legacy_leaf_uuid {
        output.push_str(&format!("\nlegacy_leaf_uuid={leaf_uuid}"));
    }
    Ok(output)
}

/// 恢复 workspace/TS JSONL 会话消息。
///
/// `identifier` 支持 Rust `.poemai/sessions` ID、TS UUID、以及显式 `.jsonl` 路径。
/// UUID 查找会先尝试当前 workspace，再按 TS `getLastSessionLog()` 语义 fallback 到
/// `<config_home>/projects` 下的其他 project。
#[cfg(test)]
pub(crate) fn restore_workspace_session_messages(
    context: &CliContext,
    identifier: &str,
) -> Result<Vec<Message>, CliError> {
    restore_workspace_session(context, identifier).map(|restored| restored.messages)
}

/// Workspace resume result shared by `poem resume` and `query --resume`.
///
/// Legacy TS JSONL resume can contain metadata entries that Rust cannot yet
/// fully apply to live TUI/runtime state. The fields are still carried
/// structurally here so callers do not need to rescan the transcript later.
#[derive(Debug, Clone)]
pub struct RestoredWorkspaceSession {
    pub session_id: SessionId,
    pub legacy_leaf_uuid: Option<String>,
    pub transcript_path: PathBuf,
    pub summary: String,
    pub messages: Vec<Message>,
    pub metadata: Option<LegacyResumeMetadata>,
    /// Verified portable runtime context for canonical Rust sessions.
    pub bundle: Option<SessionBundleEnvelope>,
}

/// Import one checksummed portable bundle into the current workspace and
/// return the same restored object consumed by query and TUI resume paths.
pub fn import_workspace_session_bundle(
    context: &CliContext,
    path: &str,
) -> Result<RestoredWorkspaceSession, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let path = PathBuf::from(path.trim());
    if path.as_os_str().is_empty() {
        return Err(CliError::InvalidInput {
            reason: t("cli.session.importRequiresPath"),
        });
    }
    let path = if path.is_absolute() {
        path
    } else {
        context.workspace_root.join(path)
    };
    let envelope = SessionBundleEnvelope::read_from(&path).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.session.importReadFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    let metadata = metadata_from_bundle(&envelope).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.session.importMetadataInvalid",
            &[("error", &error.to_string())],
        ),
    })?;
    import_bundle_atomically(
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions"),
        &envelope,
        &metadata,
    )
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.session.importTransactionFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    restore_workspace_session(context, envelope.bundle.session_id.as_str())
}

pub fn render_workspace_session_import(
    context: &CliContext,
    path: &str,
) -> Result<String, CliError> {
    let restored = import_workspace_session_bundle(context, path)?;
    Ok(format!(
        "import: {}\nrestored_messages={}\ntranscript={}\nruntime_context=bundle-v{}",
        restored.session_id.as_str(),
        restored.messages.len(),
        restored.transcript_path.display(),
        restored
            .bundle
            .as_ref()
            .map_or(0, |value| value.bundle.schema_version)
    ))
}

/// 将会话范围的、非扩展的运行时策略应用于已验证的捆绑包。
/// 未知工具永远不会在此处构建：常规注册表构建器稍后会将此白名单与实际安装的工具取交集。
pub fn apply_restored_bundle_runtime(
    context: &mut CliContext,
    envelope: &SessionBundleEnvelope,
) -> Result<(), CliError> {
    envelope.verify().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.session.bundleVerifyFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    if let Some(prompt) = envelope
        .bundle
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
    {
        context
            .config
            .insert("overrideSystemPrompt".to_string(), prompt.to_string());
    }

    let mut tools = Vec::with_capacity(envelope.bundle.tool_schemas.len());
    for (index, schema) in envelope.bundle.tool_schemas.iter().enumerate() {
        let name = schema
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| CliError::Config {
                reason: t_with_params(
                    "cli.session.toolSchemaNoName",
                    &[("index", &index.to_string())],
                ),
            })?;
        tools.push(name.to_string());
    }
    tools.sort();
    if tools.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(CliError::Config {
            reason: t("cli.session.duplicateToolSchema"),
        });
    }

    let existing = context.capability_policy.take().unwrap_or_default();
    context.capability_policy = Some(AgentCapabilityPolicy {
        allowed_tools: Some(intersect_optional_allowlist(existing.allowed_tools, tools)),
        disallowed_tools: existing.disallowed_tools,
        allowed_skills: Some(intersect_optional_allowlist(
            existing.allowed_skills,
            envelope.bundle.skills.clone(),
        )),
        allowed_mcp_servers: Some(intersect_optional_allowlist(
            existing.allowed_mcp_servers,
            envelope.bundle.mcp_servers.clone(),
        )),
    });
    context.config.insert(
        "restoredSessionBundleVersion".to_string(),
        envelope.bundle.schema_version.to_string(),
    );
    context.config.insert(
        "restoredSessionBundleChecksum".to_string(),
        envelope.checksum_sha256.clone(),
    );
    Ok(())
}

fn intersect_optional_allowlist(
    existing: Option<Vec<String>>,
    mut imported: Vec<String>,
) -> Vec<String> {
    imported.sort();
    imported.dedup();
    let Some(existing) = existing else {
        return imported;
    };
    let existing = existing
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    imported.retain(|value| existing.contains(value));
    imported
}

pub(crate) fn resumed_session_notice(context: &CliContext) -> Message {
    let model = crate::runtime::effective_model_id_for_context(
        context,
        context
            .runtime_config
            .project
            .api
            .model
            .as_deref()
            .unwrap_or_else(|| poem_utils::model_registry::default_model_id()),
    );
    let facts = poem_agent::builtin_prompt_catalog::PromptContext::default()
        .fact("event:native_session_restored")
        .value("cwd", context.workspace_root.display());
    Message::text(
        MessageRole::User,
        poem_agent::builtin_prompt_catalog::scenario_with_context(&model, "session_resume", &facts),
    )
    .with_meta(true)
}

pub fn restore_workspace_session(
    context: &CliContext,
    identifier: &str,
) -> Result<RestoredWorkspaceSession, CliError> {
    let mut restored = restore_workspace_session_impl(context, identifier)?;
    if let Some(state) =
        crate::context_state::load_session_context_state(context, &restored.session_id)?
    {
        state.apply_runtime_state(context)?;
        if !state.history().is_empty() {
            restored.messages = state.history().to_vec();
        }
    }
    // Repeated text and tool messages are valid conversation history. Never deduplicate by content.
    Ok(restored)
}

fn restore_workspace_session_impl(
    context: &CliContext,
    identifier: &str,
) -> Result<RestoredWorkspaceSession, CliError> {
    let trimmed = identifier.trim();
    if trimmed.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.sessionIdCannotBeEmpty").to_string(),
        });
    }

    if let Some(parsed) = parse_session_identifier(trimmed) {
        if let Some(jsonl_file) = parsed.jsonl_file {
            return restore_legacy_jsonl_path(
                context,
                parsed.session_id,
                Path::new(&jsonl_file),
                None,
            );
        }
        if parsed.is_url {
            return Err(CliError::Config {
                reason: t("cli.urlResumeRequiresRemoteIngress").to_string(),
            });
        }
    }

    let session_id = SessionId::new(trimmed).map_err(|_| {
        resume_legacy_custom_title_error(context, trimmed).unwrap_or_else(|| CliError::Config {
            reason: t_with_params("cli.session.identifierNotFound", &[("id", trimmed)]),
        })
    })?;
    match restore_rust_workspace_transcript(context, &session_id) {
        Ok(restored) => Ok(restored),
        Err(_) => match restore_legacy_uuid_transcript(context, &session_id) {
            Ok(restored) => Ok(restored),
            Err(_) => restore_legacy_custom_title_transcript(context, trimmed),
        },
    }
}

fn restore_rust_workspace_transcript(
    context: &CliContext,
    session_id: &SessionId,
) -> Result<RestoredWorkspaceSession, CliError> {
    let store = session_store(context);
    let text = store
        .load_transcript_text(session_id)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.sessionNotFoundOrUnreadable",
                &[("id", session_id.as_str()), ("error", &error.to_string())],
            ),
        })?;
    let transcript = Transcript::decode_text(&text).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.sessionTranscriptCannotRestore",
            &[("error", &error.to_string())],
        ),
    })?;
    let messages = transcript
        .restored_model_messages()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.sessionMessagesCannotRestore",
                &[("error", &error.to_string())],
            ),
        })?;
    let bundle_path = store
        .transcript_path(session_id)
        .parent()
        .map(|parent| parent.join("bundle.v1.json"));
    let bundle = match bundle_path {
        Some(path) if path.exists() => Some(SessionBundleEnvelope::read_from(&path).map_err(
            |error| CliError::Config {
                reason: t_with_params(
                    "cli.session.bundleInvalid",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            },
        )?),
        _ => None,
    };
    Ok(RestoredWorkspaceSession {
        session_id: session_id.clone(),
        legacy_leaf_uuid: None,
        transcript_path: store.transcript_path(session_id),
        summary: transcript.recovery_summary(),
        messages,
        metadata: None,
        bundle,
    })
}

fn restore_legacy_uuid_transcript(
    context: &CliContext,
    session_id: &SessionId,
) -> Result<RestoredWorkspaceSession, CliError> {
    let store = legacy_project_store(context);
    let log = store
        .find_last_session_log(session_id, Some(&context.workspace_root), &[])
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.tsProjectJsonlSessionNotFound",
                &[("id", session_id.as_str())],
            ),
        })?;
    restore_legacy_jsonl_path(
        context,
        session_id.clone(),
        &log.full_path,
        Some(session_id),
    )
}

fn restore_legacy_custom_title_transcript(
    context: &CliContext,
    title: &str,
) -> Result<RestoredWorkspaceSession, CliError> {
    let matches = legacy_custom_title_matches(context, title)?;

    match matches.as_slice() {
        [log] => restore_legacy_jsonl_path(context, log.session_id.clone(), &log.full_path, None),
        [] => Err(session_not_found_error(title)),
        _ => Err(multiple_title_matches_error(title, matches.len())),
    }
}

fn resume_legacy_custom_title_error(context: &CliContext, title: &str) -> Option<CliError> {
    match legacy_custom_title_matches(context, title) {
        Ok(matches) if matches.len() > 1 => {
            Some(multiple_title_matches_error(title, matches.len()))
        }
        Ok(_) => Some(session_not_found_error(title)),
        Err(error) => Some(error),
    }
}

fn legacy_custom_title_matches(
    context: &CliContext,
    title: &str,
) -> Result<Vec<poem_session::LegacyLiteSessionLog>, CliError> {
    let worktree_paths = git_worktree_paths(&context.workspace_root);
    legacy_custom_title_matches_with_worktrees(context, title, &worktree_paths)
}

fn legacy_custom_title_matches_with_worktrees(
    context: &CliContext,
    title: &str,
    worktree_paths: &[PathBuf],
) -> Result<Vec<poem_session::LegacyLiteSessionLog>, CliError> {
    legacy_custom_title_search_with_worktrees(context, title, true, worktree_paths)
}

fn legacy_custom_title_search_with_worktrees(
    context: &CliContext,
    query: &str,
    exact: bool,
    worktree_paths: &[PathBuf],
) -> Result<Vec<poem_session::LegacyLiteSessionLog>, CliError> {
    let normalized_title = query.trim().to_lowercase();
    let store = legacy_project_store(context);
    Ok(store
        .list_same_repo_lite_logs(&context.workspace_root, worktree_paths, None)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?
        .into_iter()
        .filter(|log| {
            log.custom_title.as_deref().is_some_and(|custom_title| {
                let title = custom_title.trim().to_lowercase();
                if exact {
                    title == normalized_title
                } else {
                    title.contains(&normalized_title)
                }
            })
        })
        .collect::<Vec<_>>())
}

fn git_worktree_paths(cwd: &Path) -> Vec<PathBuf> {
    let Ok(output) = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(cwd)
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_git_worktree_porcelain_paths(&stdout, cwd)
}

fn parse_git_worktree_porcelain_paths(output: &str, cwd: &Path) -> Vec<PathBuf> {
    let mut paths = output
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    paths.sort();
    let Some(current_index) = paths
        .iter()
        .position(|path| cwd == path || cwd.starts_with(path))
    else {
        return paths;
    };
    let current = paths.remove(current_index);
    let mut ordered = vec![current];
    ordered.extend(paths);
    ordered
}

fn session_not_found_error(identifier: &str) -> CliError {
    CliError::Config {
        reason: t_with_params("cli.session.identifierNotFound", &[("id", identifier)]),
    }
}

fn multiple_title_matches_error(identifier: &str, count: usize) -> CliError {
    CliError::Config {
        reason: t_with_params(
            "cli.session.multipleTitleMatches",
            &[("count", &count.to_string()), ("identifier", identifier)],
        ),
    }
}

fn restore_legacy_jsonl_path(
    context: &CliContext,
    session_id: SessionId,
    path: &Path,
    preferred_session_id: Option<&SessionId>,
) -> Result<RestoredWorkspaceSession, CliError> {
    let store = legacy_project_store(context);
    let restored = store
        .load_resumable_conversation_with_metadata_from_path(path, preferred_session_id)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let conversation = restored.conversation;
    let session_id = restored.session_id.unwrap_or(session_id);
    if let Some(slug) = &restored.metadata.plan_slug {
        context
            .plan_slug_cache
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.planSlugCacheLockPoisoned").to_string(),
            })?
            .set(session_id.clone(), slug.clone());
        if let Err(error) =
            recover_legacy_resume_plan_file_if_remote(context, &session_id, &restored.metadata)
        {
            eprintln!(
                "{}",
                t_with_params(
                    "cli.session.legacyPlanRecoveryWarn",
                    &[("error", &error.to_string())]
                )
            );
        }
    }
    if legacy_jsonl_contains_skill_listing_attachment(path) {
        let agent_key = crate::command::skill_listing_agent_key(context);
        context
            .skill_listing_state
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.skillListingStateLockPoisoned").to_string(),
            })?
            .suppress_next_by_agent
            .insert(agent_key);
    }
    let summary = format!(
        "messages={};turn_interruption={:?}",
        conversation.messages.len(),
        conversation.turn_interruption_state
    );
    Ok(RestoredWorkspaceSession {
        session_id,
        legacy_leaf_uuid: restored.leaf_uuid,
        transcript_path: restored.full_path,
        summary,
        messages: conversation.messages,
        metadata: Some(restored.metadata),
        bundle: None,
    })
}

fn legacy_jsonl_contains_skill_listing_attachment(path: &Path) -> bool {
    let Ok(source) = fs::read_to_string(path) else {
        return false;
    };
    source.lines().any(|line| {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        value.get("type").and_then(Value::as_str) == Some("attachment")
            && value
                .get("attachment")
                .and_then(|attachment| attachment.get("type"))
                .and_then(Value::as_str)
                == Some("skill_listing")
    })
}

fn recover_legacy_resume_plan_file_if_remote(
    context: &CliContext,
    session_id: &SessionId,
    metadata: &LegacyResumeMetadata,
) -> Result<(), CliError> {
    let Some(plan) = metadata.recovered_plan_content.as_deref() else {
        return Ok(());
    };
    if !is_remote_file_persistence_environment(context) {
        return Ok(());
    }
    let plan_path = crate::runtime::session_plan_file_path_for_runtime(context, session_id)?;
    match fs::read_to_string(&plan_path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if let Some(parent) = plan_path.parent() {
                fs::create_dir_all(parent).map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "cli.session.createPlanDirFailed",
                        &[
                            ("path", &parent.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                })?;
            }
            atomic_write_text(&plan_path, plan).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.session.restorePlanFailed",
                    &[
                        ("path", &plan_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })
        }
        Err(error) => Err(CliError::Config {
            reason: t_with_params(
                "cli.session.readPlanFailed",
                &[
                    ("path", &plan_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        }),
    }
}

#[allow(dead_code)]
pub(crate) fn copy_legacy_plan_for_fork(
    context: &CliContext,
    original_slug: Option<&str>,
    target_session_id: &SessionId,
) -> Result<bool, CliError> {
    copy_legacy_plan_for_fork_with_generator(
        context,
        original_slug,
        target_session_id,
        &mut poem_session::DefaultWordSlugGenerator,
    )
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ForkedLegacyConversation {
    pub session_id: SessionId,
    pub fork_path: PathBuf,
    pub message_count: usize,
    pub copied_plan: bool,
    pub custom_title: String,
}

#[allow(dead_code)]
pub(crate) fn fork_legacy_jsonl_conversation(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
) -> Result<ForkedLegacyConversation, CliError> {
    fork_legacy_jsonl_conversation_with_title(
        context,
        source_path,
        target_session_id,
        None,
        &mut poem_session::DefaultWordSlugGenerator,
    )
}

#[allow(dead_code)]
pub(crate) fn fork_legacy_jsonl_conversation_with_custom_title(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
    custom_title: Option<&str>,
) -> Result<ForkedLegacyConversation, CliError> {
    fork_legacy_jsonl_conversation_with_title(
        context,
        source_path,
        target_session_id,
        custom_title,
        &mut poem_session::DefaultWordSlugGenerator,
    )
}

#[allow(dead_code)]
pub(crate) fn fork_rust_transcript_conversation_with_custom_title(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
    custom_title: Option<&str>,
) -> Result<ForkedLegacyConversation, CliError> {
    fork_rust_transcript_conversation_with_generator(
        context,
        source_path,
        target_session_id,
        custom_title,
        &mut poem_session::DefaultWordSlugGenerator,
    )
}

fn fork_rust_transcript_conversation_with_generator(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
    custom_title: Option<&str>,
    generator: &mut impl WordSlugGenerator,
) -> Result<ForkedLegacyConversation, CliError> {
    let source = fs::read_to_string(source_path).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    let transcript = Transcript::decode_text(&source).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    let (boundary, custom_title) = crate::branch::branch_spec(custom_title)?;
    let mut messages = transcript
        .restored_messages()
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    if let Some(count) = boundary {
        if count > messages.len() {
            return Err(CliError::InvalidInput {
                reason: t("cli.session.branchBoundaryExceeds"),
            });
        }
        messages.truncate(count);
    }
    if messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.noMessagesToFork").to_string(),
        });
    }
    let root = poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
        .join("sessions");
    let store = FileSessionStore::new(root.clone());
    let custom_title = unique_fork_title(
        context,
        &root,
        custom_title.unwrap_or(&derive_fork_first_prompt_from_messages(&messages)),
    )?;
    let mut fork = if transcript
        .entries
        .iter()
        .any(|entry| entry.kind == "message_record")
    {
        Transcript {
            entries: transcript
                .entries
                .iter()
                .filter(|entry| matches!(entry.kind.as_str(), "message_record" | "message_json"))
                .cloned()
                .collect(),
        }
    } else {
        Transcript::from_messages(&messages).map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?
    };
    if let Some(count) = boundary {
        fork.entries.truncate(count);
    }
    for entry in &mut fork.entries {
        if let Some(mut record) =
            entry
                .canonical_message_record()
                .map_err(|error| CliError::Config {
                    reason: error.to_string(),
                })?
        {
            if let Some(metadata) = record.metadata.as_object_mut() {
                metadata.insert(
                    "id".into(),
                    serde_json::Value::String(uuid::Uuid::new_v4().to_string()),
                );
            }
            *entry =
                poem_session::TranscriptEntry::canonical_message(record.message, record.metadata)
                    .map_err(|error| CliError::Config {
                    reason: error.to_string(),
                })?;
        }
    }
    let now = chrono::Utc::now().to_rfc3339();
    fork.entries.insert(0, poem_session::TranscriptEntry { kind: "session_metadata".into(), text: serde_json::json!({
        "title": custom_title, "created_at": now, "updated_at": now, "status": "active", "agent": null,
        "working_directory": context.workspace_root.to_string_lossy(),
        "forked_from": source_path.to_string_lossy()
    }).to_string() });
    let fork_path = store
        .save_transcript(&target_session_id, &fork)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let copied_plan =
        copy_legacy_plan_for_fork_with_generator(context, None, &target_session_id, generator)?;
    Ok(ForkedLegacyConversation {
        session_id: target_session_id,
        fork_path,
        message_count: messages.len(),
        copied_plan,
        custom_title,
    })
}

#[allow(dead_code)]
fn fork_legacy_jsonl_conversation_with_generator(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
    generator: &mut impl WordSlugGenerator,
) -> Result<ForkedLegacyConversation, CliError> {
    fork_legacy_jsonl_conversation_with_title(
        context,
        source_path,
        target_session_id,
        None,
        generator,
    )
}

fn fork_legacy_jsonl_conversation_with_title(
    context: &CliContext,
    source_path: &Path,
    target_session_id: SessionId,
    custom_title: Option<&str>,
    generator: &mut impl WordSlugGenerator,
) -> Result<ForkedLegacyConversation, CliError> {
    let source = fs::read_to_string(source_path).map_err(|error| CliError::Config {
        reason: t_with_params(
            "session.readForkTranscriptFailed",
            &[
                ("path", &source_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    if source.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.noConversationToFork").to_string(),
        });
    }
    let rows = parse_legacy_jsonl_values(&source)?;
    let mut main_messages = rows
        .iter()
        .filter(|row| is_legacy_fork_message(row))
        .cloned()
        .collect::<Vec<_>>();
    let (boundary, custom_title) = crate::branch::branch_spec(custom_title)?;
    if let Some(count) = boundary {
        let message_count = main_messages
            .iter()
            .filter(|row| row.get("type").and_then(Value::as_str) != Some("progress"))
            .count();
        if count > message_count {
            return Err(CliError::InvalidInput {
                reason: t("cli.session.branchBoundaryExceeds"),
            });
        }
        let mut seen = 0;
        let retained = main_messages
            .iter()
            .take_while(|row| {
                if row.get("type").and_then(Value::as_str) != Some("progress") {
                    seen += 1;
                }
                seen <= count
            })
            .count();
        main_messages.truncate(retained);
    }
    if main_messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.noMessagesToFork").to_string(),
        });
    }
    let original_session_id = main_messages
        .iter()
        .find_map(|row| row.get("sessionId").and_then(Value::as_str))
        .map(ToString::to_string);
    let original_slug = main_messages
        .iter()
        .find_map(|row| row.get("slug").and_then(Value::as_str))
        .map(ToString::to_string);
    let source_project_dir = source_path.parent().ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.forkSourcePathMissingParent",
            &[("path", &source_path.display().to_string())],
        ),
    })?;
    let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
    let canonical_projects_dir = legacy_store.projects_dir();
    let fork_path = if source_project_dir.starts_with(&canonical_projects_dir) {
        source_project_dir.join(format!("{}.jsonl", target_session_id.as_str()))
    } else {
        legacy_store.transcript_path(&context.workspace_root, &target_session_id)
    };
    let project_dir = fork_path.parent().ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.forkTargetPathMissingParent",
            &[("path", &fork_path.display().to_string())],
        ),
    })?;
    fs::create_dir_all(project_dir).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.createForkTranscriptDirFailed",
            &[
                ("path", &project_dir.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    let mut lines = Vec::with_capacity(main_messages.len() + 1);
    let mut parent_uuid: Option<String> = None;
    for row in &mut main_messages {
        let original_uuid = row
            .get("uuid")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let Some(object) = row.as_object_mut() else {
            continue;
        };
        object.insert(
            "sessionId".to_string(),
            Value::String(target_session_id.as_str().to_string()),
        );
        object.insert(
            "parentUuid".to_string(),
            parent_uuid
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        object.insert("isSidechain".to_string(), Value::Bool(false));
        if let (Some(original_session_id), Some(original_uuid)) =
            (original_session_id.as_deref(), original_uuid.as_deref())
        {
            object.insert(
                "forkedFrom".to_string(),
                serde_json::json!({
                    "sessionId": original_session_id,
                    "messageUuid": original_uuid,
                }),
            );
        }
        lines.push(
            serde_json::to_string(row).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.serializeForkTranscriptFailed",
                    &[("error", &error.to_string())],
                ),
            })?,
        );
        if row.get("type").and_then(Value::as_str) != Some("progress") {
            parent_uuid = original_uuid;
        }
    }
    for row in fork_sidechain_entries(&rows, original_session_id.as_deref(), &target_session_id) {
        lines.push(
            serde_json::to_string(&row).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.serializeForkSidechainFailed",
                    &[("error", &error.to_string())],
                ),
            })?,
        );
    }
    for row in
        fork_session_metadata_entries(&rows, original_session_id.as_deref(), &target_session_id)
    {
        lines.push(
            serde_json::to_string(&row).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.serializeForkTranscriptMetadataFailed",
                    &[("error", &error.to_string())],
                ),
            })?,
        );
    }
    let content_replacements =
        fork_content_replacement_entries(&rows, original_session_id.as_deref(), &target_session_id);
    for row in content_replacements {
        lines.push(
            serde_json::to_string(&row).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.serializeForkContentReplacementFailed",
                    &[("error", &error.to_string())],
                ),
            })?,
        );
    }
    let title_base = custom_title
        .and_then(|title| {
            let trimmed = title.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .map(ToString::to_string)
        .unwrap_or_else(|| derive_fork_first_prompt(&main_messages));
    let custom_title = unique_fork_title(context, source_project_dir, &title_base)?;
    atomic_write_text(&fork_path, &format!("{}\n", lines.join("\n"))).map_err(|error| {
        CliError::Config {
            reason: t_with_params(
                "cli.writeForkTranscriptFailed",
                &[
                    ("path", &fork_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        }
    })?;
    append_legacy_custom_title(&fork_path, &target_session_id, &custom_title)?;
    let copied_plan = copy_legacy_plan_for_fork_with_generator(
        context,
        original_slug.as_deref(),
        &target_session_id,
        generator,
    )?;
    Ok(ForkedLegacyConversation {
        session_id: target_session_id,
        fork_path,
        message_count: main_messages.len(),
        copied_plan,
        custom_title,
    })
}

fn parse_legacy_jsonl_values(source: &str) -> Result<Vec<Value>, CliError> {
    let mut rows = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        rows.push(
            serde_json::from_str(trimmed).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?,
        );
    }
    Ok(rows)
}

fn is_legacy_fork_message(value: &Value) -> bool {
    matches!(
        value.get("type").and_then(Value::as_str),
        Some("user" | "assistant" | "system" | "attachment" | "progress")
    ) && !value
        .get("isSidechain")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn fork_content_replacement_entries(
    rows: &[Value],
    original_session_id: Option<&str>,
    target_session_id: &SessionId,
) -> Vec<Value> {
    let Some(original_session_id) = original_session_id else {
        return Vec::new();
    };
    let replacements = rows
        .iter()
        .filter(|row| {
            row.get("type").and_then(Value::as_str) == Some("content-replacement")
                && row.get("sessionId").and_then(Value::as_str) == Some(original_session_id)
        })
        .flat_map(|row| {
            row.get("replacements")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    if replacements.is_empty() {
        Vec::new()
    } else {
        vec![serde_json::json!({
            "type": "content-replacement",
            "sessionId": target_session_id.as_str(),
            "replacements": replacements,
        })]
    }
}

fn fork_sidechain_entries(
    rows: &[Value],
    original_session_id: Option<&str>,
    target_session_id: &SessionId,
) -> Vec<Value> {
    let Some(original_session_id) = original_session_id else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| {
            matches!(
                row.get("type").and_then(Value::as_str),
                Some("user" | "assistant" | "system" | "attachment" | "progress")
            ) && row.get("sessionId").and_then(Value::as_str) == Some(original_session_id)
                && row
                    .get("isSidechain")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        })
        .filter_map(|row| {
            let mut forked = row.clone();
            let object = forked.as_object_mut()?;
            object.insert(
                "sessionId".to_string(),
                Value::String(target_session_id.as_str().to_string()),
            );
            Some(forked)
        })
        .collect()
}

fn fork_session_metadata_entries(
    rows: &[Value],
    original_session_id: Option<&str>,
    target_session_id: &SessionId,
) -> Vec<Value> {
    let Some(original_session_id) = original_session_id else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| row.get("sessionId").and_then(Value::as_str) == Some(original_session_id))
        .filter(|row| {
            !matches!(
                row.get("type").and_then(Value::as_str),
                Some(
                    "user"
                        | "assistant"
                        | "system"
                        | "attachment"
                        | "progress"
                        | "custom-title"
                        | "content-replacement"
                )
            )
        })
        .filter_map(|row| {
            let mut forked = row.clone();
            let object = forked.as_object_mut()?;
            object.insert(
                "sessionId".to_string(),
                Value::String(target_session_id.as_str().to_string()),
            );
            Some(forked)
        })
        .collect()
}

fn append_legacy_custom_title(
    path: &Path,
    session_id: &SessionId,
    custom_title: &str,
) -> Result<(), CliError> {
    poem_session::enqueue_and_flush_jsonl_value(
        path,
        &serde_json::json!({
            "type": "custom-title",
            "customTitle": custom_title,
            "sessionId": session_id.as_str(),
        }),
    )
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.appendForkCustomTitleFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })
}

fn legacy_content_from_protocol_message(message: &Message) -> Value {
    if message.content.len() == 1
        && let Some(text) = message.content.first().and_then(ContentBlock::as_text)
    {
        return Value::String(text.to_string());
    }
    Value::Array(
        message
            .content
            .iter()
            .map(legacy_content_block_from_protocol)
            .collect(),
    )
}

fn legacy_content_block_from_protocol(block: &ContentBlock) -> Value {
    match block {
        ContentBlock::Text { text } => serde_json::json!({
            "type": "text",
            "text": text,
        }),
        ContentBlock::ToolUse {
            id,
            name,
            input_json,
        } => serde_json::json!({
            "type": "tool_use",
            "id": id.as_str(),
            "name": name,
            "input": serde_json::from_str::<Value>(input_json).unwrap_or(Value::Null),
        }),
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => serde_json::json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id.as_str(),
            "content": content,
            "is_error": is_error,
        }),
        ContentBlock::ToolResultBlocks {
            tool_use_id,
            content,
            is_error,
        } => serde_json::json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id.as_str(),
            "content": content
                .iter()
                .map(legacy_tool_result_block_from_protocol)
                .collect::<Vec<_>>(),
            "is_error": is_error,
        }),
        ContentBlock::Image {
            media_type,
            data,
            detail,
        } => {
            let mut value = serde_json::json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": media_type,
                    "data": data,
                },
            });
            if let Some(detail) = detail {
                value["detail"] = serde_json::json!(detail);
            }
            value
        }
        ContentBlock::Thinking { thinking, state } => serde_json::json!({
            "type": "thinking",
            "thinking": thinking,
            "provider_state": state,
        }),
        ContentBlock::Audio { .. } => {
            serde_json::to_value(block).unwrap_or(serde_json::Value::Null)
        }
        ContentBlock::Document { media_type, data } => serde_json::json!({
            "type": "document",
            "source": {
                "type": "base64",
                "media_type": media_type,
                "data": data,
            },
        }),
    }
}

fn legacy_tool_result_block_from_protocol(block: &ToolResultContentBlock) -> Value {
    match block {
        ToolResultContentBlock::Text { text } => serde_json::json!({
            "type": "text",
            "text": text,
        }),
        ToolResultContentBlock::ToolReference { tool_name } => serde_json::json!({
            "type": "tool_reference",
            "tool_name": tool_name,
        }),
        ToolResultContentBlock::Image { media_type, data } => serde_json::json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": media_type,
                "data": data,
            },
        }),
    }
}

fn derive_fork_first_prompt(messages: &[Value]) -> String {
    let fallback = "messages.branchedConversation";
    let Some(user_message) = messages
        .iter()
        .find(|row| row.get("type").and_then(Value::as_str) == Some("user"))
    else {
        return fallback.to_string();
    };
    let content = user_message
        .get("message")
        .and_then(|message| message.get("content"));
    let raw = match content {
        Some(Value::String(text)) => Some(text.as_str()),
        Some(Value::Array(blocks)) => blocks.iter().find_map(|block| {
            (block.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| block.get("text").and_then(Value::as_str))
                .flatten()
        }),
        _ => None,
    };
    let Some(raw) = raw else {
        return fallback.to_string();
    };
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = js_utf16_prefix(&normalized, 100);
    if title.is_empty() {
        fallback.to_string()
    } else {
        title
    }
}

fn derive_fork_first_prompt_from_messages(messages: &[Message]) -> String {
    let values = messages
        .iter()
        .map(|message| {
            serde_json::json!({
                "type": message.role.as_str(),
                "message": {
                    "role": message.role.as_str(),
                    "content": legacy_content_from_protocol_message(message),
                },
            })
        })
        .collect::<Vec<_>>();
    derive_fork_first_prompt(&values)
}

fn js_utf16_prefix(value: &str, max_units: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (index, ch) in value.char_indices() {
        let width = ch.len_utf16();
        if units + width > max_units {
            break;
        }
        units += width;
        end = index + ch.len_utf8();
    }
    value[..end].to_string()
}

fn unique_fork_title(
    context: &CliContext,
    project_dir: &Path,
    base_name: &str,
) -> Result<String, CliError> {
    let worktree_paths = git_worktree_paths(&context.workspace_root);
    unique_fork_title_with_worktrees(context, project_dir, base_name, &worktree_paths)
}

fn unique_fork_title_with_worktrees(
    context: &CliContext,
    project_dir: &Path,
    base_name: &str,
    worktree_paths: &[PathBuf],
) -> Result<String, CliError> {
    let candidate = format!("{base_name} (Branch)");
    let mut exact_titles = project_custom_titles(project_dir)?;
    exact_titles.extend(
        legacy_custom_title_search_with_worktrees(context, &candidate, true, worktree_paths)?
            .into_iter()
            .filter_map(|log| log.custom_title),
    );
    if !exact_titles
        .iter()
        .any(|title| title.trim().eq_ignore_ascii_case(candidate.trim()))
    {
        return Ok(candidate);
    }

    let mut existing_titles = project_custom_titles(project_dir)?;
    existing_titles.extend(
        legacy_custom_title_search_with_worktrees(
            context,
            &format!("{base_name} (Branch"),
            false,
            worktree_paths,
        )?
        .into_iter()
        .filter_map(|log| log.custom_title),
    );
    let mut used_numbers = std::collections::BTreeSet::<u64>::new();
    used_numbers.insert(1);
    let prefix = format!("{base_name} (Branch");
    let normalized_prefix = prefix.to_lowercase();
    for title in existing_titles {
        if !title.trim().to_lowercase().contains(&normalized_prefix) {
            continue;
        }
        let trimmed = title.trim();
        if trimmed == candidate {
            used_numbers.insert(1);
        } else if let Some(number_text) = trimmed
            .strip_prefix(&format!("{base_name} (Branch "))
            .and_then(|rest| rest.strip_suffix(')'))
            && !number_text.is_empty()
            && number_text.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(number) = number_text.parse::<u64>()
        {
            used_numbers.insert(number);
        }
    }
    let mut next = 2;
    while used_numbers.contains(&next) {
        next += 1;
    }
    Ok(format!("{base_name} (Branch {next})"))
}

fn project_custom_titles(project_dir: &Path) -> Result<Vec<String>, CliError> {
    if !project_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut titles = Vec::new();
    for entry in fs::read_dir(project_dir).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.readProjectSessionsDirFailed",
            &[
                ("path", &project_dir.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })? {
        let entry = entry.map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.readProjectSessionEntryFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let Ok(row) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if row.get("type").and_then(Value::as_str) == Some("custom-title")
                && let Some(title) = row.get("customTitle").and_then(Value::as_str)
            {
                titles.push(title.to_string());
            }
        }
    }
    Ok(titles)
}

fn copy_legacy_plan_for_fork_with_generator(
    context: &CliContext,
    original_slug: Option<&str>,
    target_session_id: &SessionId,
    generator: &mut impl WordSlugGenerator,
) -> Result<bool, CliError> {
    let Some(original_slug) = original_slug else {
        return Ok(false);
    };
    let plans_dir = crate::runtime::plans_directory_for_runtime(context);
    fs::create_dir_all(&plans_dir).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.createPlansDirFailed",
            &[
                ("path", &plans_dir.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    let mut cache = context
        .plan_slug_cache
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.planSlugCacheLockPoisoned").to_string(),
        })?;
    match cache.copy_plan_for_fork_with(original_slug, target_session_id, &plans_dir, generator) {
        Ok(Some(_)) => Ok(true),
        Ok(None) => Ok(false),
        Err(_) => Ok(false),
    }
}

fn is_remote_file_persistence_environment(context: &CliContext) -> bool {
    let kind = context
        .config
        .get("POEM_CODE_ENVIRONMENT_KIND")
        .map(String::as_str)
        .or_else(|| context.config.get("environmentKind").map(String::as_str))
        .map(str::to_string)
        .or_else(|| std::env::var("POEM_CODE_ENVIRONMENT_KIND").ok());
    matches!(kind.as_deref(), Some("byoc") | Some("anthropic_cloud"))
}

fn render_legacy_resume_metadata(metadata: &LegacyResumeMetadata) -> String {
    let mut lines = Vec::new();
    lines.push("legacy_metadata=true".to_string());
    if let Some(value) = &metadata.custom_title {
        lines.push(format!("custom_title={value}"));
    }
    if let Some(value) = &metadata.plan_slug {
        lines.push(format!("plan_slug={value}"));
    }
    if let Some(value) = &metadata.tag {
        lines.push(format!("tag={value}"));
    }
    if let Some(value) = &metadata.agent_name {
        lines.push(format!("agent_name={value}"));
    }
    if let Some(value) = &metadata.agent_color {
        lines.push(format!("agent_color={value}"));
    }
    if let Some(value) = &metadata.agent_setting {
        lines.push(format!("agent_setting={value}"));
    }
    if let Some(mode) = &metadata.mode {
        let mode = match mode {
            LegacySessionMode::Coordinator => "coordinator",
            LegacySessionMode::Normal => "normal",
        };
        lines.push(format!("mode={mode}"));
    }
    match &metadata.worktree_state {
        LegacyWorktreeState::NeverRecorded => {}
        LegacyWorktreeState::Exited => lines.push("worktree_state=exited".to_string()),
        LegacyWorktreeState::Active(worktree) => {
            lines.push("worktree_state=active".to_string());
            lines.push(format!("worktree_path={}", worktree.worktree_path));
            lines.push(format!("worktree_name={}", worktree.worktree_name));
            if let Some(value) = &worktree.worktree_branch {
                lines.push(format!("worktree_branch={value}"));
            }
        }
    }
    if let Some(value) = metadata.pr_number {
        lines.push(format!("pr_number={value}"));
    }
    if let Some(value) = &metadata.pr_url {
        lines.push(format!("pr_url={value}"));
    }
    if let Some(value) = &metadata.pr_repository {
        lines.push(format!("pr_repository={value}"));
    }
    format!("\n{}", lines.join("\n"))
}

/// 创建当前 workspace 的文件会话存储。
///
/// `context` 是 CLI 上下文；返回值指向 `.poemai/sessions`。
fn session_store(context: &CliContext) -> FileSessionStore {
    FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions"),
    )
}

fn legacy_project_store(context: &CliContext) -> LegacyProjectSessionStore {
    LegacyProjectSessionStore::new(context.workspace_root.join(".poem"))
}

#[cfg(test)]
mod tests {
    use super::{
        append_legacy_custom_title, apply_restored_bundle_runtime,
        copy_legacy_plan_for_fork_with_generator, derive_fork_first_prompt,
        fork_legacy_jsonl_conversation, fork_legacy_jsonl_conversation_with_generator,
        fork_legacy_jsonl_conversation_with_title, import_workspace_session_bundle,
        legacy_custom_title_matches_with_worktrees, parse_git_worktree_porcelain_paths,
        render_remote_session_info, render_workspace_session_list, render_workspace_session_resume,
        restore_workspace_session, restore_workspace_session_messages,
        unique_fork_title_with_worktrees,
    };
    use crate::CliContext;
    use crate::command::AgentCapabilityPolicy;
    use poem_i18n::t;
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
    use poem_session::{
        FileSessionStore, LegacyProjectSessionStore, SessionError, SessionStore, Transcript,
        WordSlugGenerator,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 构造临时上下文。
    fn temp_context() -> CliContext {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-session-{nonce}")))
    }

    #[test]
    fn restored_bundle_runtime_applies_prompt_and_intersects_capabilities() {
        let session_id = SessionId::new("bundle-runtime-policy").unwrap();
        let mut bundle = poem_session::SessionBundleV1::new(&session_id, Transcript::default());
        bundle.system_prompt = Some("restored system".to_string());
        bundle.tool_schemas = vec![
            serde_json::json!({"name":"Read"}),
            serde_json::json!({"name":"Write"}),
        ];
        bundle.skills = vec!["review".to_string(), "test".to_string()];
        bundle.mcp_servers = vec!["filesystem".to_string(), "memory".to_string()];
        let envelope = poem_session::SessionBundleEnvelope::seal(bundle).unwrap();
        let mut context = temp_context();
        context.capability_policy = Some(AgentCapabilityPolicy {
            allowed_tools: Some(vec!["Read".to_string(), "Bash".to_string()]),
            disallowed_tools: vec!["Write".to_string()],
            allowed_skills: Some(vec!["review".to_string()]),
            allowed_mcp_servers: Some(vec!["filesystem".to_string()]),
        });

        apply_restored_bundle_runtime(&mut context, &envelope).unwrap();

        assert_eq!(context.config["overrideSystemPrompt"], "restored system");
        let policy = context.capability_policy.unwrap();
        assert_eq!(policy.allowed_tools.unwrap(), ["Read"]);
        assert_eq!(policy.disallowed_tools, ["Write"]);
        assert_eq!(policy.allowed_skills.unwrap(), ["review"]);
        assert_eq!(policy.allowed_mcp_servers.unwrap(), ["filesystem"]);
    }

    #[test]
    fn workspace_bundle_import_commits_and_restores_complete_runtime_context() {
        let _env = crate::test_env::lock();
        let context = temp_context();
        fs::create_dir_all(&context.workspace_root).unwrap();
        let session_id = SessionId::new("bundle-cli-import").unwrap();
        let messages = vec![Message::text(MessageRole::User, "portable message")];
        let mut bundle = poem_session::SessionBundleV1::new(
            &session_id,
            Transcript::from_messages(&messages).unwrap(),
        );
        bundle.system_prompt = Some("portable prompt".to_string());
        bundle.tool_schemas = vec![serde_json::json!({"name":"Read"})];
        bundle.skills = vec!["review".to_string()];
        bundle.mcp_servers = vec!["filesystem".to_string()];
        bundle.metadata = serde_json::json!({
            "title": "Portable CLI",
            "compression": {"compactGeneration": 3},
            "trace": {"traceId": "trace-cli-import"}
        });
        let source = context.workspace_root.join("portable.json");
        poem_session::SessionBundleEnvelope::seal(bundle)
            .unwrap()
            .write_to(&source)
            .unwrap();

        let restored = import_workspace_session_bundle(&context, "portable.json").unwrap();

        assert_eq!(restored.session_id, session_id);
        assert_eq!(restored.messages, messages);
        let restored_bundle = restored.bundle.unwrap();
        assert_eq!(
            restored_bundle.bundle.system_prompt.as_deref(),
            Some("portable prompt")
        );
        assert_eq!(restored_bundle.bundle.skills, ["review"]);
        assert_eq!(restored_bundle.bundle.mcp_servers, ["filesystem"]);
        assert_eq!(
            restored_bundle.bundle.metadata["trace"]["traceId"],
            "trace-cli-import"
        );
        assert!(restored.transcript_path.exists());
        assert!(
            restored
                .transcript_path
                .parent()
                .unwrap()
                .join("bundle.v1.json")
                .exists()
        );
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn append_legacy_custom_title_appends_jsonl_line_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-session-jsonl-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("session.jsonl");
        let session_id = SessionId::new("11111111-1111-4111-8111-111111111111").unwrap();

        append_legacy_custom_title(&path, &session_id, "Alpha").unwrap();
        append_legacy_custom_title(&path, &session_id, "Beta").unwrap();

        let content = fs::read_to_string(&path).unwrap();
        assert!(content.ends_with('\n'));
        let records = content
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            records,
            vec![
                serde_json::json!({"type":"custom-title","customTitle":"Alpha","sessionId":session_id.as_str()}),
                serde_json::json!({"type":"custom-title","customTitle":"Beta","sessionId":session_id.as_str()}),
            ]
        );

        let _ = fs::remove_dir_all(&root);
    }

    struct FixedSlugGenerator {
        candidates: Vec<&'static str>,
        index: usize,
    }

    impl FixedSlugGenerator {
        fn new(candidates: Vec<&'static str>) -> Self {
            Self {
                candidates,
                index: 0,
            }
        }
    }

    impl WordSlugGenerator for FixedSlugGenerator {
        fn generate_word_slug(&mut self) -> Result<String, SessionError> {
            let candidate =
                self.candidates
                    .get(self.index)
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: t("cli.testSlugCandidatesInsufficient").to_string(),
                    })?;
            self.index += 1;
            Ok((*candidate).to_string())
        }
    }

    fn assert_no_atomic_temp_leftovers(dir: &std::path::Path) {
        let leftovers = fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn remote_session_info_matches_ts_session_command_boundary() {
        let mut context = temp_context();

        let unavailable = render_remote_session_info(&context, None).unwrap_err();
        let unavailable = unavailable.to_string();
        assert!(unavailable.contains("session: fail-closed"));
        assert!(unavailable.contains("Not in remote mode"));
        assert!(unavailable.contains("will not reinterpret `/session` as local transcript list"));

        context.config.insert(
            "remoteSessionUrl".to_string(),
            "https://poem.ai/code/session/abc".to_string(),
        );
        let output = render_remote_session_info(&context, None).unwrap();
        assert!(output.starts_with("session: remote"));
        assert!(output.contains("remote_session_url=https://poem.ai/code/session/abc"));
        assert!(output.contains("qr_code=not-rendered"));

        let injected =
            render_remote_session_info(&context, Some("https://override/session")).unwrap();
        assert!(injected.contains("remote_session_url=https://override/session"));
    }

    /// 校验 workspace session list 读取真实 transcript。
    #[test]
    fn workspace_session_list_reads_store() {
        let context = temp_context();
        let session_id = SessionId::new("session-real").unwrap();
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
            QueryEvent::Finished { session_id },
        ]);
        store
            .save_transcript(&SessionId::new("session-real").unwrap(), &transcript)
            .unwrap();
        let output = render_workspace_session_list(&context).unwrap();
        assert!(output.contains("会话 ID：session-real") && output.contains("可恢复会话：1"));
    }

    /// 校验 workspace session list 不回退到 `CliContext::snapshot().sessions`。
    #[test]
    fn workspace_session_list_does_not_fabricate_snapshot_sessions() {
        let context = temp_context();

        let output = render_workspace_session_list(&context).unwrap();

        assert!(output.contains("session: <empty>") && output.contains("可恢复会话：0"));
        assert!(!output.contains("session-001"));
    }

    /// 校验 workspace session resume 返回 transcript 摘要。
    #[test]
    fn workspace_session_resume_reads_summary() {
        let context = temp_context();
        let session_id = SessionId::new("session-resume").unwrap();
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
            QueryEvent::Usage {
                input_tokens: 1,
                output_tokens: 2,
            },
            QueryEvent::Finished {
                session_id: session_id.clone(),
            },
        ]);
        store.save_transcript(&session_id, &transcript).unwrap();
        let output = render_workspace_session_resume(&context, "session-resume").unwrap();
        assert!(output.contains("resume: session-resume"));
        assert!(output.contains("usage=1"));
        assert!(output.contains("restored_messages=1"));
    }

    /// 校验 session resume 支持显式 TS `.jsonl` 文件。
    #[test]
    fn workspace_session_resume_reads_explicit_ts_jsonl_path() {
        let context = temp_context();
        let path = context.workspace_root.join("external.jsonl");
        fs::create_dir_all(&context.workspace_root).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        )
        .unwrap();

        let output = render_workspace_session_resume(&context, path.to_str().unwrap()).unwrap();

        assert!(output.contains("resume: "));
        assert!(output.contains("restored_messages=2"));
        assert!(output.contains("external.jsonl"));
    }

    /// 校验显式 TS `.jsonl` resume 会按 leaf session 恢复并暴露 metadata。
    #[test]
    fn workspace_session_resume_explicit_ts_jsonl_path_restores_leaf_metadata() {
        let context = temp_context();
        let path = context.workspace_root.join("external-metadata.jsonl");
        fs::create_dir_all(&context.workspace_root).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","slug":"amber-coding-river","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"leaf prompt"}}
{"type":"assistant","uuid":"assistant-leaf","parentUuid":"leaf","sessionId":"22222222-2222-4222-8222-222222222222","slug":"later-slug-ignored","timestamp":"2026-06-05T00:02:30.000Z","message":{"role":"assistant","content":"leaf answer"}}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"source title"}
{"type":"custom-title","sessionId":"22222222-2222-4222-8222-222222222222","customTitle":"leaf title"}
{"type":"tag","sessionId":"22222222-2222-4222-8222-222222222222","tag":"migration"}
{"type":"agent-name","sessionId":"22222222-2222-4222-8222-222222222222","agentName":"Navigator"}
{"type":"agent-color","sessionId":"22222222-2222-4222-8222-222222222222","agentColor":"cyan"}
{"type":"agent-setting","sessionId":"22222222-2222-4222-8222-222222222222","agentSetting":"researcher"}
{"type":"mode","sessionId":"22222222-2222-4222-8222-222222222222","mode":"coordinator"}
{"type":"worktree-state","sessionId":"22222222-2222-4222-8222-222222222222","worktreeSession":null}
{"type":"pr-link","sessionId":"22222222-2222-4222-8222-222222222222","prNumber":42,"prUrl":"https://example.test/pr/42","prRepository":"owner/repo"}
"#,
        )
        .unwrap();

        let output = render_workspace_session_resume(&context, path.to_str().unwrap()).unwrap();
        let restored = restore_workspace_session(&context, path.to_str().unwrap()).unwrap();

        assert!(output.contains("resume: 22222222-2222-4222-8222-222222222222"));
        assert_eq!(restored.legacy_leaf_uuid.as_deref(), Some("assistant-leaf"));
        assert!(output.contains("legacy_leaf_uuid=assistant-leaf"));
        assert!(output.contains("legacy_metadata=true"));
        assert!(output.contains("custom_title=leaf title"));
        assert!(output.contains("plan_slug=amber-coding-river"));
        assert!(output.contains("tag=migration"));
        assert!(output.contains("agent_name=Navigator"));
        assert!(output.contains("agent_color=cyan"));
        assert!(output.contains("agent_setting=researcher"));
        assert!(output.contains("mode=coordinator"));
        assert!(output.contains("worktree_state=exited"));
        assert!(output.contains("pr_number=42"));
        assert!(output.contains("pr_url=https://example.test/pr/42"));
        assert!(output.contains("pr_repository=owner/repo"));
        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.custom_title.as_deref()),
            Some("leaf title")
        );
        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.plan_slug.as_deref()),
            Some("amber-coding-river")
        );
        let plan_path = context
            .plan_slug_cache
            .lock()
            .unwrap()
            .plan_file_path(
                &restored.session_id,
                &context.workspace_root.join("plans"),
                None,
            )
            .unwrap();
        assert_eq!(plan_path.file_name().unwrap(), "amber-coding-river.md");
    }

    #[test]
    fn workspace_session_resume_local_missing_plan_does_not_write_recovered_content_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let path = context.workspace_root.join("local-plan-recovery.jsonl");
        fs::create_dir_all(&context.workspace_root).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-plan","name":"ExitPlanMode","input":{"plan":"recovered plan"}}]}}
"#,
        )
        .unwrap();

        let restored = restore_workspace_session(&context, path.to_str().unwrap()).unwrap();
        let plan_path = context
            .workspace_root
            .join("plans")
            .join("amber-coding-river.md");

        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.recovered_plan_content.as_deref()),
            Some("recovered plan")
        );
        assert!(!plan_path.exists());
        assert_eq!(
            context
                .plan_slug_cache
                .lock()
                .unwrap()
                .plan_file_path(
                    &restored.session_id,
                    &context.workspace_root.join("plans"),
                    None,
                )
                .unwrap()
                .file_name()
                .unwrap(),
            "amber-coding-river.md"
        );
    }

    #[test]
    fn workspace_session_resume_remote_missing_plan_writes_recovered_snapshot_like_ts() {
        let mut context = temp_context();
        context
            .config
            .insert("POEM_CODE_ENVIRONMENT_KIND".to_string(), "byoc".to_string());
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let path = context.workspace_root.join("remote-plan-recovery.jsonl");
        fs::create_dir_all(&context.workspace_root).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-plan","name":"ExitPlanMode","input":{"plan":"assistant fallback"}}]}}
{"type":"system","subtype":"file_snapshot","content":"File snapshot","level":"info","isMeta":true,"snapshotFiles":[{"key":"plan","path":"old/path.md","content":"snapshot recovered plan"}]}
"#,
        )
        .unwrap();

        let restored = restore_workspace_session(&context, path.to_str().unwrap()).unwrap();
        let plan_path = context
            .workspace_root
            .join("plans")
            .join("amber-coding-river.md");

        assert_eq!(
            restored.session_id.as_str(),
            "11111111-1111-4111-8111-111111111111"
        );
        assert_eq!(
            fs::read_to_string(plan_path).unwrap(),
            "snapshot recovered plan"
        );
    }

    #[test]
    fn workspace_session_resume_remote_existing_plan_is_not_overwritten_like_ts() {
        let mut context = temp_context();
        context.config.insert(
            "POEM_CODE_ENVIRONMENT_KIND".to_string(),
            "anthropic_cloud".to_string(),
        );
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let path = context.workspace_root.join("remote-plan-existing.jsonl");
        let plan_path = context
            .workspace_root
            .join("plans")
            .join("amber-coding-river.md");
        fs::create_dir_all(plan_path.parent().unwrap()).unwrap();
        fs::write(&plan_path, "existing plan").unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-plan","name":"ExitPlanMode","input":{"plan":"recovered plan"}}]}}
"#,
        )
        .unwrap();

        let _ = restore_workspace_session(&context, path.to_str().unwrap()).unwrap();

        assert_eq!(fs::read_to_string(plan_path).unwrap(), "existing plan");
    }

    #[test]
    fn copy_legacy_plan_for_fork_without_slug_does_not_generate_target_slug_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        fs::create_dir_all(&context.workspace_root).unwrap();
        let target_session_id = SessionId::new("session-plan-fork-no-slug").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let copied = copy_legacy_plan_for_fork_with_generator(
            &context,
            None,
            &target_session_id,
            &mut generator,
        )
        .unwrap();

        assert!(!copied);
        assert_eq!(generator.index, 0);
        assert_eq!(
            context
                .plan_slug_cache
                .lock()
                .unwrap()
                .get_or_generate_with(
                    &target_session_id,
                    &context.workspace_root.join("plans"),
                    &mut generator,
                )
                .unwrap(),
            "bright-building-anchor"
        );
        assert_eq!(generator.index, 1);
    }

    #[test]
    fn copy_legacy_plan_for_fork_missing_original_keeps_new_target_slug_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        fs::create_dir_all(&context.workspace_root).unwrap();
        let target_session_id = SessionId::new("session-plan-fork-missing-original").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let copied = copy_legacy_plan_for_fork_with_generator(
            &context,
            Some("amber-coding-river"),
            &target_session_id,
            &mut generator,
        )
        .unwrap();

        assert!(!copied);
        assert_eq!(
            context
                .plan_slug_cache
                .lock()
                .unwrap()
                .plan_file_path(
                    &target_session_id,
                    &context.workspace_root.join("plans"),
                    None,
                )
                .unwrap()
                .file_name()
                .unwrap(),
            "bright-building-anchor.md"
        );
        assert!(
            !context
                .workspace_root
                .join("plans")
                .join("bright-building-anchor.md")
                .exists()
        );
    }

    #[test]
    fn copy_legacy_plan_for_fork_copies_to_new_slug_used_by_runtime_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let plans_dir = context.workspace_root.join("plans");
        fs::create_dir_all(&plans_dir).unwrap();
        fs::write(
            plans_dir.join("amber-coding-river.md"),
            "1. Fork from this plan",
        )
        .unwrap();
        let target_session_id = SessionId::new("session-plan-fork-runtime").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let copied = copy_legacy_plan_for_fork_with_generator(
            &context,
            Some("amber-coding-river"),
            &target_session_id,
            &mut generator,
        )
        .unwrap();

        assert!(copied);
        assert_eq!(
            fs::read_to_string(plans_dir.join("bright-building-anchor.md")).unwrap(),
            "1. Fork from this plan"
        );
        let runtime_path =
            crate::runtime::session_plan_file_path_for_runtime(&context, &target_session_id)
                .unwrap();
        assert_eq!(runtime_path, plans_dir.join("bright-building-anchor.md"));
        assert_ne!(runtime_path, plans_dir.join("amber-coding-river.md"));
    }

    #[test]
    fn fork_legacy_jsonl_conversation_rewrites_main_chain_and_copies_plan_like_ts_branch() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let source_path = context
            .workspace_root
            .join("legacy-project")
            .join("source.jsonl");
        let plans_dir = context.workspace_root.join("plans");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::create_dir_all(&plans_dir).unwrap();
        fs::write(
            plans_dir.join("amber-coding-river.md"),
            "1. Original branch plan",
        )
        .unwrap();
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"first prompt"}}
{"type":"assistant","uuid":"answer","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"answer"}}
{"type":"assistant","uuid":"side","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","isSidechain":true,"timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":"side answer"}}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","replacements":[{"kind":"tool-result","toolUseId":"tool-1","replacement":"stub"}]}
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("22222222-2222-4222-8222-222222222222").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let forked = fork_legacy_jsonl_conversation_with_generator(
            &context,
            &source_path,
            target_session_id.clone(),
            &mut generator,
        )
        .unwrap();

        assert_eq!(forked.session_id, target_session_id);
        assert_eq!(forked.message_count, 2);
        assert!(forked.copied_plan);
        assert_eq!(
            fs::read_to_string(plans_dir.join("bright-building-anchor.md")).unwrap(),
            "1. Original branch plan"
        );

        let fork_text = fs::read_to_string(&forked.fork_path).unwrap();
        assert!(fork_text.ends_with('\n'));
        let raw_lines = fork_text.lines().collect::<Vec<_>>();
        assert_eq!(raw_lines.len(), 5);
        assert!(raw_lines.iter().all(|line| !line.trim().is_empty()));
        let rows = raw_lines
            .iter()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["sessionId"], target_session_id.as_str());
        assert_eq!(rows[0]["parentUuid"], serde_json::Value::Null);
        assert_eq!(
            rows[0]["forkedFrom"]["sessionId"],
            "11111111-1111-4111-8111-111111111111"
        );
        assert_eq!(rows[0]["forkedFrom"]["messageUuid"], "root");
        assert_eq!(rows[1]["sessionId"], target_session_id.as_str());
        assert_eq!(rows[1]["parentUuid"], "root");
        assert_eq!(rows[1]["forkedFrom"]["messageUuid"], "answer");
        assert_eq!(rows[2]["uuid"], "side");
        assert_eq!(rows[2]["isSidechain"], true);
        assert_eq!(rows[2]["sessionId"], target_session_id.as_str());
        assert_eq!(rows[3]["type"], "content-replacement");
        assert_eq!(rows[3]["sessionId"], target_session_id.as_str());
        assert_eq!(rows[3]["replacements"][0]["toolUseId"], "tool-1");
        assert_eq!(rows[4]["type"], "custom-title");
        assert_eq!(rows[4]["sessionId"], target_session_id.as_str());
        assert_eq!(rows[4]["customTitle"], "first prompt (Branch)");
        assert_eq!(forked.custom_title, "first prompt (Branch)");

        let runtime_path =
            crate::runtime::session_plan_file_path_for_runtime(&context, &target_session_id)
                .unwrap();
        assert_eq!(runtime_path, plans_dir.join("bright-building-anchor.md"));
        assert_no_atomic_temp_leftovers(forked.fork_path.parent().unwrap());
        assert_no_atomic_temp_leftovers(&plans_dir);
    }

    #[test]
    fn fork_legacy_jsonl_conversation_preserves_metadata_sidechain_and_replacements_across_directories()
     {
        let context = temp_context();
        let source_root = std::env::temp_dir().join(format!(
            "poem-cli-foreign-fork-source-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        let source_path = source_root.join("foreign.jsonl");
        fs::create_dir_all(&source_root).expect("create foreign source root");
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"user","content":"foreign prompt"}}
{"type":"assistant","uuid":"side","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","isSidechain":true,"message":{"role":"assistant","content":"preserve sidechain"}}
{"type":"tag","sessionId":"11111111-1111-4111-8111-111111111111","tag":"investigation"}
{"type":"agent-name","sessionId":"11111111-1111-4111-8111-111111111111","agentName":"Navigator"}
{"type":"mode","sessionId":"11111111-1111-4111-8111-111111111111","mode":"plan"}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","replacements":[{"kind":"tool-result","toolUseId":"tool-foreign","replacement":"exact replacement"}]}
"#,
        )
        .expect("write foreign transcript");
        let target_session_id = SessionId::new("22222222-2222-4222-8222-222222222222")
            .expect("valid target session id");

        let forked =
            fork_legacy_jsonl_conversation(&context, &source_path, target_session_id.clone())
                .expect("fork foreign transcript");
        let target_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        assert_eq!(
            forked.fork_path,
            target_store.transcript_path(&context.workspace_root, &target_session_id)
        );
        assert_ne!(forked.fork_path.parent(), source_path.parent());

        let rows = fs::read_to_string(&forked.fork_path)
            .expect("read target fork")
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).expect("valid target JSONL")
            })
            .collect::<Vec<_>>();
        assert!(
            rows.iter()
                .all(|row| row["sessionId"] == target_session_id.as_str())
        );
        assert!(rows.iter().any(|row| {
            row["type"] == "assistant"
                && row["uuid"] == "side"
                && row["isSidechain"] == true
                && row["message"]["content"] == "preserve sidechain"
        }));
        assert!(
            rows.iter()
                .any(|row| row["type"] == "tag" && row["tag"] == "investigation")
        );
        assert!(
            rows.iter()
                .any(|row| { row["type"] == "agent-name" && row["agentName"] == "Navigator" })
        );
        assert!(
            rows.iter()
                .any(|row| row["type"] == "mode" && row["mode"] == "plan")
        );
        assert!(rows.iter().any(|row| {
            row["type"] == "content-replacement"
                && row["replacements"][0]["toolUseId"] == "tool-foreign"
                && row["replacements"][0]["replacement"] == "exact replacement"
        }));

        let _ = fs::remove_dir_all(&source_root);
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn fork_legacy_jsonl_conversation_without_slug_does_not_generate_plan_slug_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let source_path = context
            .workspace_root
            .join("legacy-project")
            .join("source-no-slug.jsonl");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"first prompt"}}
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("33333333-3333-4333-8333-333333333333").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let forked = fork_legacy_jsonl_conversation_with_generator(
            &context,
            &source_path,
            target_session_id.clone(),
            &mut generator,
        )
        .unwrap();

        assert_eq!(forked.message_count, 1);
        assert!(!forked.copied_plan);
        assert_eq!(generator.index, 0);
        assert_eq!(
            context
                .plan_slug_cache
                .lock()
                .unwrap()
                .get_or_generate_with(
                    &target_session_id,
                    &context.workspace_root.join("plans"),
                    &mut generator,
                )
                .unwrap(),
            "bright-building-anchor"
        );
        assert_eq!(generator.index, 1);
    }

    #[test]
    fn fork_legacy_jsonl_conversation_derives_unique_branch_title_like_ts() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let project_dir = context.workspace_root.join("legacy-project-title");
        let source_path = project_dir.join("source.jsonl");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(
            project_dir.join("existing-1.jsonl"),
            r#"{"type":"custom-title","sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","customTitle":"Long prompt with extra whitespace (Branch)"}
"#,
        )
        .unwrap();
        fs::write(
            project_dir.join("existing-2.jsonl"),
            r#"{"type":"custom-title","sessionId":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","customTitle":"Long prompt with extra whitespace (Branch 2)"}
"#,
        )
        .unwrap();
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":[{"type":"image","source":{}},{"type":"text","text":"Long   prompt\nwith\t extra whitespace"}]}}
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("44444444-4444-4444-8444-444444444444").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["unused"]);

        let forked = fork_legacy_jsonl_conversation_with_generator(
            &context,
            &source_path,
            target_session_id.clone(),
            &mut generator,
        )
        .unwrap();

        assert_eq!(
            forked.custom_title,
            "Long prompt with extra whitespace (Branch 3)"
        );
        let rows = fs::read_to_string(&forked.fork_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.last().unwrap()["type"], "custom-title");
        assert_eq!(
            rows.last().unwrap()["customTitle"],
            "Long prompt with extra whitespace (Branch 3)"
        );
        assert_eq!(generator.index, 0);
    }

    #[test]
    fn fork_legacy_jsonl_conversation_uses_custom_title_base_like_ts_branch_args() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let project_dir = context.workspace_root.join("legacy-project-custom-title");
        let source_path = project_dir.join("source.jsonl");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"first prompt"}}
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("55555555-5555-4555-8555-555555555555").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["unused"]);

        let forked = fork_legacy_jsonl_conversation_with_title(
            &context,
            &source_path,
            target_session_id,
            Some("  My Title  "),
            &mut generator,
        )
        .unwrap();

        assert_eq!(forked.custom_title, "My Title (Branch)");
        let rows = fs::read_to_string(&forked.fork_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.last().unwrap()["customTitle"], "My Title (Branch)");
    }

    #[test]
    fn fork_legacy_jsonl_conversation_counts_only_ts_regex_title_matches() {
        let mut context = temp_context();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let project_dir = context.workspace_root.join("legacy-project-title-regex");
        let source_path = project_dir.join("source.jsonl");
        fs::create_dir_all(&project_dir).unwrap();
        for (index, title) in [
            "fix [a+b]? (Branch)",
            "fix [a+b]? (Branch 2)",
            "Other fix [a+b]? (Branch 3)",
            "fix [a+b]? (Branch xyz)",
            "fix [a+b]? (Branch 4) extra",
            "FIX [A+B]? (BRANCH 5)",
        ]
        .iter()
        .enumerate()
        {
            fs::write(
                project_dir.join(format!("existing-{index}.jsonl")),
                format!(
                    r#"{{"type":"custom-title","sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa{index}","customTitle":"{title}"}}
"#
                ),
            )
            .unwrap();
        }
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"ignored"}}
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("66666666-6666-4666-8666-666666666666").unwrap();
        let mut generator = FixedSlugGenerator::new(vec!["unused"]);

        let forked = fork_legacy_jsonl_conversation_with_title(
            &context,
            &source_path,
            target_session_id,
            Some("fix [a+b]?"),
            &mut generator,
        )
        .unwrap();

        assert_eq!(forked.custom_title, "fix [a+b]? (Branch 3)");
    }

    #[test]
    fn fork_first_prompt_truncates_by_js_utf16_units_like_ts_slice() {
        let grin = "\u{1f600}";
        let content = format!("{}tail", grin.repeat(60));
        let messages = vec![serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": content
            }
        })];

        assert_eq!(derive_fork_first_prompt(&messages), grin.repeat(50));
    }

    #[test]
    fn fork_first_prompt_missing_text_returns_missing_translate_key_like_ts() {
        let messages = vec![serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{ "type": "image", "source": { "type": "base64", "data": "AA==" } }]
            }
        })];

        assert_eq!(
            derive_fork_first_prompt(&messages),
            "messages.branchedConversation"
        );
    }

    #[test]
    fn fork_legacy_jsonl_conversation_uses_missing_translate_key_fallback_like_ts() {
        let context = temp_context();
        let source_path = context
            .workspace_root
            .join("legacy-project")
            .join("source-empty-title.jsonl");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(
            &source_path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"77777777-7777-4777-8777-777777777777","message":{"role":"user","content":[{"type":"text","text":"    "}]} }
"#,
        )
        .unwrap();
        let target_session_id = SessionId::new("88888888-8888-4888-8888-888888888888").unwrap();

        let forked =
            fork_legacy_jsonl_conversation(&context, &source_path, target_session_id).unwrap();

        assert_eq!(
            forked.custom_title,
            "messages.branchedConversation (Branch)"
        );
    }

    /// 校验 UUID resume 通过 TS projects 全局 fallback 找到其他 project 的 JSONL。
    #[test]
    fn workspace_session_resume_falls_back_to_all_ts_projects_for_uuid() {
        let context = temp_context();
        let session_id = SessionId::new("22222222-2222-4222-8222-222222222222").unwrap();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        let other_cwd = context.workspace_root.join("other-project");
        let path = legacy_store.transcript_path(&other_cwd, &session_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"22222222-2222-4222-8222-222222222222","cwd":"D:/other","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"from other project"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"restored"}}
"#,
        )
        .unwrap();

        let output = render_workspace_session_resume(&context, session_id.as_str()).unwrap();
        let messages = restore_workspace_session_messages(&context, session_id.as_str()).unwrap();

        assert!(output.contains("resume: 22222222-2222-4222-8222-222222222222"));
        assert!(output.contains("restored_messages=2"));
        assert_eq!(messages[0].text_content(), "from other project");
        assert_eq!(messages[1].text_content(), "restored");
    }

    /// 校验 UUID fallback 到其他 TS project 时同样读取 session-scoped metadata。
    #[test]
    fn workspace_session_resume_uuid_fallback_restores_ts_project_metadata() {
        let context = temp_context();
        let session_id = SessionId::new("33333333-3333-4333-8333-333333333333").unwrap();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        let other_cwd = context.workspace_root.join("other-project-with-metadata");
        let path = legacy_store.transcript_path(&other_cwd, &session_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"33333333-3333-4333-8333-333333333333","cwd":"D:/other","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"from other project"}}
{"type":"custom-title","sessionId":"33333333-3333-4333-8333-333333333333","customTitle":"fallback title"}
{"type":"tag","sessionId":"33333333-3333-4333-8333-333333333333","tag":"fallback-tag"}
{"type":"worktree-state","sessionId":"33333333-3333-4333-8333-333333333333","worktreeSession":{"originalCwd":"D:/repo","worktreePath":"D:/repo-wt","worktreeName":"feature-wt","worktreeBranch":"feature/a","sessionId":"33333333-3333-4333-8333-333333333333"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"33333333-3333-4333-8333-333333333333","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"restored"}}
"#,
        )
        .unwrap();

        let output = render_workspace_session_resume(&context, session_id.as_str()).unwrap();
        let restored = restore_workspace_session(&context, session_id.as_str()).unwrap();

        assert!(output.contains("custom_title=fallback title"));
        assert!(output.contains("tag=fallback-tag"));
        assert!(output.contains("worktree_state=active"));
        assert!(output.contains("worktree_path=D:/repo-wt"));
        assert!(output.contains("worktree_name=feature-wt"));
        assert!(output.contains("worktree_branch=feature/a"));
        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.custom_title.as_deref()),
            Some("fallback title")
        );
        assert_eq!(restored.messages.len(), 2);
    }

    /// 校验 `/resume <title>` 会按旧 TS custom title 精确匹配恢复会话。
    #[test]
    fn workspace_session_resume_matches_legacy_custom_title_like_ts_resume_arg() {
        let context = temp_context();
        let session_id = SessionId::new("44444444-4444-4444-8444-444444444444").unwrap();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        let path = legacy_store.transcript_path(&context.workspace_root, &session_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"44444444-4444-4444-8444-444444444444","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"title prompt"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"44444444-4444-4444-8444-444444444444","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"title answer"}}
{"type":"custom-title","sessionId":"44444444-4444-4444-8444-444444444444","customTitle":"Focus Session"}
"#,
        )
        .unwrap();

        let restored = restore_workspace_session(&context, "focus session").unwrap();

        assert_eq!(restored.session_id, session_id);
        assert_eq!(restored.legacy_leaf_uuid.as_deref(), Some("a1"));
        assert_eq!(restored.transcript_path, path);
        assert_eq!(restored.messages.len(), 2);
        assert_eq!(restored.messages[0].text_content(), "title prompt");
        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.custom_title.as_deref()),
            Some("Focus Session")
        );
    }

    /// 校验 custom title 搜索使用旧 TS `toLowerCase().trim()` 的 Unicode 语义。
    #[test]
    fn workspace_session_resume_custom_title_unicode_case_matches_ts_to_lower_case() {
        let context = temp_context();
        let session_id = SessionId::new("48484848-4848-4448-8448-484848484848").unwrap();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        let path = legacy_store.transcript_path(&context.workspace_root, &session_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"48484848-4848-4448-8448-484848484848","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"unicode title prompt"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"48484848-4848-4448-8448-484848484848","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"unicode title answer"}}
{"type":"custom-title","sessionId":"48484848-4848-4448-8448-484848484848","customTitle":"Ärger Session"}
"#,
        )
        .unwrap();

        let restored = restore_workspace_session(&context, " ärger session ").unwrap();

        assert_eq!(restored.session_id, session_id);
        assert_eq!(restored.legacy_leaf_uuid.as_deref(), Some("a1"));
        assert_eq!(restored.transcript_path, path);
        assert_eq!(
            restored
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.custom_title.as_deref()),
            Some("Ärger Session")
        );
    }

    /// 校验 custom title 多命中时返回旧 TS `/resume <arg>` 的用户可见错误文案。
    #[test]
    fn workspace_session_resume_custom_title_multiple_matches_uses_ts_error_text() {
        let context = temp_context();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        for (session_id, prompt) in [
            (
                "55555555-5555-4555-8555-555555555555",
                "first duplicate title",
            ),
            (
                "66666666-6666-4666-8666-666666666666",
                "second duplicate title",
            ),
        ] {
            let session_id = SessionId::new(session_id).unwrap();
            let path = legacy_store.transcript_path(&context.workspace_root, &session_id);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                format!(
                    r#"
{{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"{}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"{}"}}}}
{{"type":"custom-title","sessionId":"{}","customTitle":"Duplicate Title"}}
"#,
                    session_id.as_str(),
                    prompt,
                    session_id.as_str()
                ),
            )
            .unwrap();
        }

        let error = restore_workspace_session(&context, "Duplicate Title").unwrap_err();

        assert!(error.to_string().contains(
            "Found 2 sessions matching Duplicate Title. Please use /resume to pick a specific session."
        ));
    }

    /// 校验 `/resume <arg>` 无 UUID/path/title 命中时返回旧 TS not-found 文案。
    #[test]
    fn workspace_session_resume_missing_title_uses_ts_not_found_text() {
        let context = temp_context();

        let error = restore_workspace_session(&context, "Missing Title").unwrap_err();

        assert!(
            error
                .to_string()
                .contains("Session Missing Title was not found.")
        );
    }

    /// 校验 custom title 搜索会包含 same-repo worktree project 目录。
    #[test]
    fn workspace_session_custom_title_search_includes_same_repo_worktrees_like_ts() {
        let context = temp_context();
        let worktree = context.workspace_root.join("feature-worktree");
        let session_id = SessionId::new("77777777-7777-4777-8777-777777777777").unwrap();
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        let path = legacy_store.transcript_path(&worktree, &session_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"77777777-7777-4777-8777-777777777777","cwd":"D:/repo-wt","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"worktree prompt"}}
{"type":"custom-title","sessionId":"77777777-7777-4777-8777-777777777777","customTitle":"Worktree Title"}
"#,
        )
        .unwrap();

        let matches = legacy_custom_title_matches_with_worktrees(
            &context,
            " worktree title ",
            std::slice::from_ref(&worktree),
        )
        .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].session_id, session_id);
        assert_eq!(matches[0].full_path, path);
    }

    /// 校验 fork title 唯一化沿用 TS same-repo worktree custom-title 搜索范围。
    #[test]
    fn fork_unique_title_includes_same_repo_worktree_titles_like_ts_branch() {
        let context = temp_context();
        let worktree = context.workspace_root.join("feature-worktree-title");
        let project_dir = context.workspace_root.join("legacy-project-title-current");
        let legacy_store = LegacyProjectSessionStore::new(context.workspace_root.join(".poem"));
        fs::create_dir_all(&project_dir).unwrap();
        for (session_id, title) in [
            ("88888888-8888-4888-8888-888888888888", "Foo (Branch)"),
            ("99999999-9999-4999-8999-999999999999", "Foo (Branch 2)"),
        ] {
            let session_id = SessionId::new(session_id).unwrap();
            let path = legacy_store.transcript_path(&worktree, &session_id);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                format!(
                    r#"
{{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"{}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"worktree prompt"}}}}
{{"type":"custom-title","sessionId":"{}","customTitle":"{}"}}
"#,
                    session_id.as_str(),
                    session_id.as_str(),
                    title
                ),
            )
            .unwrap();
        }

        let title = unique_fork_title_with_worktrees(
            &context,
            &project_dir,
            "Foo",
            std::slice::from_ref(&worktree),
        )
        .unwrap();

        assert_eq!(title, "Foo (Branch 3)");
    }

    /// 校验 git worktree porcelain 解析顺序对齐旧 TS：当前 worktree 在前，其余按路径排序。
    #[test]
    fn git_worktree_porcelain_paths_put_current_worktree_first_like_ts() {
        let cwd = PathBuf::from("D:/repo-wt/src");
        let output = "\
worktree D:/repo
HEAD abc
branch refs/heads/main

worktree D:/repo-z
HEAD def
branch refs/heads/z

worktree D:/repo-wt
HEAD 123
branch refs/heads/feature
";

        let paths = parse_git_worktree_porcelain_paths(output, &cwd);

        assert_eq!(
            paths,
            vec![
                PathBuf::from("D:/repo-wt"),
                PathBuf::from("D:/repo"),
                PathBuf::from("D:/repo-z"),
            ]
        );
    }
}

#[cfg(test)]
mod resume_directory_regression_tests {
    use super::*;
    #[test]
    fn resume_lists_all_workspace_conversations_and_skips_subagents() {
        let root = std::env::temp_dir().join(format!("poem-resume-list-{}", uuid::Uuid::new_v4()));
        let context = CliContext::snapshot().with_workspace_root(root.clone());
        let store = session_store(&context);
        for (id, title) in [
            ("resume-first", "First conversation"),
            ("resume-second", "Second conversation"),
            ("subagent-hidden", "Worker task"),
        ] {
            store
                .save_transcript(
                    &SessionId::new(id).unwrap(),
                    &Transcript::from_messages(&[
                        Message::text(MessageRole::User, title),
                        Message::text(MessageRole::Assistant, "Answer"),
                    ])
                    .unwrap(),
                )
                .unwrap();
        }
        let list = render_workspace_session_list(&context).unwrap();
        assert!(list.contains("可恢复会话：2"));
        assert!(list.contains("First conversation") && list.contains("Second conversation"));
        assert!(list.contains("会话 ID：resume-first") && list.contains("会话 ID：resume-second"));
        assert!(!list.contains("subagent-hidden"));
        assert!(restore_workspace_session(&context, "resume-second").is_ok());
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn process_default_session_is_unique_and_stable_within_process() {
        let first = crate::runtime::default_cli_session_id();
        assert_ne!(first.as_str(), "cli-session");
        assert_eq!(first, crate::runtime::default_cli_session_id());
        assert!(uuid::Uuid::parse_str(first.as_str()).is_ok());
    }
}

fn resume_display_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}
#[cfg(test)]
mod resume_display_tests {
    use super::*;
    #[test]
    fn strips_extended_prefix_without_breaking_unc_or_normal_paths() {
        assert_eq!(
            resume_display_path(r"\\?\D:\work\project"),
            r"D:\work\project"
        );
        assert_eq!(
            resume_display_path(r"\\?\UNC\server\share"),
            r"\\server\share"
        );
        assert_eq!(resume_display_path(r"D:\work\project"), r"D:\work\project");
    }
}
