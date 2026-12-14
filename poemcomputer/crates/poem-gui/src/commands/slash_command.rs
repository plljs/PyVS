use crate::GuiState;
use poem_gui_core::session::MessageData;
use poem_protocol::{ContentBlock, MessageRole};
use poem_session::{RollbackReversibility, RollbackWarning};
use serde::Serialize;
use std::path::PathBuf;
use tauri::State;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiSlashCommandResponse {
    pub output: String,
    pub session_id: Option<String>,
    pub refresh_messages: bool,
    pub session_title: Option<String>,
    pub follow_up_prompt: Option<String>,
}

#[tauri::command]
pub async fn execute_gui_slash_command(
    command: String,
    args: String,
    session_id: String,
    state: State<'_, GuiState>,
    app: tauri::AppHandle,
) -> Result<GuiSlashCommandResponse, String> {
    let command = command.trim().to_ascii_lowercase();
    let control_only = matches!(command.as_str(), "goal" | "compose")
        && matches!(args.trim(), "" | "status" | "pause" | "cancel");
    if state.runtime.is_querying() && !control_only {
        return Err("a query is already running; stop it before running this command".into());
    }
    state
        .runtime
        .session_handler
        .get_session(&session_id)
        .ok_or_else(|| format!("session not found: {session_id}"))?;
    let config =
        crate::commands::config::try_effective_config_for_session(Some(&session_id), &state)?;
    let working_directory = PathBuf::from(&config.working_directory);
    let fresh_context = poem_gui_core::query::load_cli_context_for_gui_workspace_with_overrides(
        &working_directory,
        crate::commands::core::query_config_overrides(&config, None)?,
    )
    .map_err(|error| format!("failed to load shared CLI context: {error}"))?;
    if control_only {
        let mut context = fresh_context;
        inject_gui_session_paths(&mut context, &working_directory, &session_id);
        let result = poem_cli::goal::execute(
            &mut context,
            &split_command_args(&args)?,
            command == "compose",
        )
        .map_err(|e| e.to_string())?;
        if matches!(args.trim(), "pause" | "cancel") {
            state.runtime.cancel_query_for_session(&session_id);
        }
        return Ok(GuiSlashCommandResponse {
            output: result.output,
            session_id: None,
            refresh_messages: false,
            session_title: None,
            follow_up_prompt: None,
        });
    }
    let shared_context = state
        .runtime
        .cli_context_for_session(&session_id, fresh_context)?;
    let session_handler = state.runtime.session_handler.clone();
    let ide_mcp_server_manager = state.runtime.ide_mcp_server_manager.clone();
    let session_agent_state = state.runtime.session_agent_state.clone();
    let gui_runtime = state.runtime.clone();
    let permission_callback = crate::commands::core::gui_permission_callback(
        app.clone(),
        gui_runtime.clone(),
        session_id.clone(),
        working_directory.to_string_lossy().into_owned(),
        config.permission_response_timeout_secs,
        shared_context.lock().runtime_config_overrides.clone(),
    );

    tokio::task::spawn_blocking(move || {
        let mut context = shared_context.lock();
        context.session_agent_state = session_agent_state;
        context.ask_user_question_runtime = Some(std::sync::Arc::new(
            crate::commands::ask_user_question::GuiAskUserQuestionRuntime::new(
                app.clone(),
                session_id.clone(),
            ),
        ));

        context.mcp_server_manager = Some(ide_mcp_server_manager);
        inject_gui_session_paths(&mut context, &working_directory, &session_id);
        let protocol_session_id =
            poem_protocol::SessionId::new(session_id.clone()).map_err(|error| error.to_string())?;
        poem_gui_core::query::install_gui_permission_resolvers(
            &mut context,
            &gui_runtime,
            &protocol_session_id,
            Some(permission_callback),
        );

        let registry = poem_cli::tui_app::shared_slash_registry(&context);
        if registry.lookup(&format!("/{command}")).is_none() {
            let commands = plugin_slash_commands(&context);
            if commands.iter().any(|(name, _)| name == &command) {
                return Err(
                    "Plugin commands require a current command catalog binding; refresh the menu"
                        .into(),
                );
            }
        }
        let command = registry
            .lookup(&format!("/{command}"))
            .ok_or_else(|| format!("unknown or disabled command: /{command}"))?;
        let mut runtime = poem_cli::SlashRuntime {
            config: context.config.clone(),
            cancelled: false,
            timeout: std::time::Duration::from_secs(30),
            allow_write: context.allow_write,
            sessions: context.sessions.clone(),
        };
        let action = registry
            .execute(&format!("/{command} {args}"), &mut runtime)
            .map_err(|e| e.to_string())?;
        if let poem_cli::SlashAction::RenderText(output) = &action {
            if command == "resume" {
                let output = poem_cli::session::render_workspace_session_list(&context)
                    .map_err(|e| e.to_string())?;
                return Ok(GuiSlashCommandResponse {
                    output,
                    session_id: None,
                    refresh_messages: false,
                    session_title: None,
                    follow_up_prompt: None,
                });
            }
            append_command_output(&session_handler, &session_id, &command, output)?;
            return Ok(GuiSlashCommandResponse {
                output: output.clone(),
                session_id: None,
                refresh_messages: true,
                session_title: None,
                follow_up_prompt: None,
            });
        }
        if matches!(action, poem_cli::SlashAction::Clear) {
            if !matches!(args.trim(), "" | "confirm" | "--force") {
                return Err("clear accepts only confirm or --force".into());
            }
            session_handler.clear_session_messages(&session_id)?;
            return Ok(GuiSlashCommandResponse {
                output: "Conversation cleared".into(),
                session_id: None,
                refresh_messages: true,
                session_title: None,
                follow_up_prompt: None,
            });
        }
        if matches!(action, poem_cli::SlashAction::Exit) {
            app.exit(0);
        }
        if let poem_cli::SlashAction::BranchConversation(title) = &action {
            let forked = poem_cli::branch::fork_conversation(&context, title.as_deref())
                .map_err(|e| e.to_string())?;
            let identifier = if forked
                .fork_path
                .extension()
                .and_then(|value| value.to_str())
                == Some("jsonl")
            {
                forked.fork_path.to_string_lossy().into_owned()
            } else {
                forked.session_id.as_str().to_string()
            };
            let restored = poem_cli::session::restore_workspace_session(&context, &identifier)
                .map_err(|e| e.to_string())?;
            let imported = project_restored_session(&session_handler, &context, restored)?;
            return Ok(GuiSlashCommandResponse {
                output: poem_cli::branch::render_fork(&forked),
                session_id: Some(imported.id),
                refresh_messages: true,
                session_title: None,
                follow_up_prompt: None,
            });
        }
        let command = match action {
            poem_cli::SlashAction::RunHostCommand { name, .. } => name,
            _ => command,
        };
        if matches!(command.as_str(), "resume" | "import") {
            if args.trim().is_empty() {
                let output = poem_cli::session::render_workspace_session_list(&context)
                    .map_err(|e| e.to_string())?;
                return Ok(GuiSlashCommandResponse {
                    output,
                    session_id: None,
                    refresh_messages: false,
                    session_title: None,
                    follow_up_prompt: None,
                });
            }
            let values = split_command_args(&args)?;
            if values.len() != 1 {
                return Err("resume/import requires one session identifier or quoted path".into());
            }
            let restored = if command == "import" {
                poem_cli::session::import_workspace_session_bundle(&context, &values[0])
            } else {
                poem_cli::session::restore_workspace_session(&context, &values[0])
            }
            .map_err(|e| e.to_string())?;
            let output = restored.summary.clone();
            let imported = project_restored_session(&session_handler, &context, restored)?;
            return Ok(GuiSlashCommandResponse {
                output,
                session_id: Some(imported.id),
                refresh_messages: true,
                session_title: None,
                follow_up_prompt: None,
            });
        }
        if matches!(command.as_str(), "goal" | "compose") {
            let result = poem_cli::goal::execute(
                &mut context,
                &split_command_args(&args)?,
                command == "compose",
            )
            .map_err(|e| e.to_string())?;
            append_command_output(&session_handler, &session_id, &command, &result.output)?;
            return Ok(GuiSlashCommandResponse {
                output: result.output,
                session_id: None,
                refresh_messages: true,
                session_title: None,
                follow_up_prompt: result.follow_up_prompt,
            });
        }
        let result = match command.as_str() {
            "compact" => run_compact(&mut context, &session_handler, &session_id, args.trim()),
            "rename" => {
                let name = if args.trim().is_empty() {
                    let conversation = session_handler
                        .get_messages_for_session(&session_id)
                        .iter()
                        .filter(|m| m.status != "command")
                        .map(|m| format!("{}: {}", m.role, m.content))
                        .collect::<Vec<_>>()
                        .join("\n");
                    poem_cli::rename::generate_session_name(&context, &conversation)
                        .map_err(|e| e.to_string())?
                        .ok_or("could not generate a session name")?
                } else {
                    split_command_args(&args)?.join(" ")
                };
                run_rename(&session_handler, &session_id, &name)
            }
            "plan" => run_plan(&mut context, args.trim()),
            "memory" => run_memory(&mut context, args.trim()),
            _ => run_shared_cli_command(&mut context, &command, &args),
        }?;

        let visible_output = strip_host_control_lines(&result.output);
        append_command_output(&session_handler, &session_id, &command, &visible_output)?;
        if command == "compact" {
            poem_cli::context_state::refresh_shared_model_history(&working_directory, &session_id)?;
        }
        Ok(GuiSlashCommandResponse {
            output: visible_output,
            session_id: None,
            refresh_messages: true,
            session_title: result.session_title,
            follow_up_prompt: result.follow_up_prompt,
        })
    })
    .await
    .map_err(|error| format!("GUI slash-command worker failed: {error}"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiRollbackWarning {
    pub tool_name: String,
    pub resource: String,
    pub reason: String,
    pub manual_action: String,
    pub reversibility: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiRollbackPlanResponse {
    pub session_id: String,
    pub target_message_id: String,
    pub removed_message_count: usize,
    pub restorable_file_count: usize,
    pub warnings: Vec<GuiRollbackWarning>,
    pub requires_manual_intervention: bool,
}

#[tauri::command]
pub async fn plan_gui_session_rollback(
    session_id: String,
    message_id: String,
    state: State<'_, GuiState>,
) -> Result<GuiRollbackPlanResponse, String> {
    let session_handler = state.runtime.session_handler.clone();
    tokio::task::spawn_blocking(move || {
        let messages = session_handler.get_messages_for_session(&session_id);
        build_gui_rollback_plan(&session_id, &message_id, &messages)
    })
    .await
    .map_err(|error| format!("GUI rollback plan worker failed: {error}"))?
}

#[tauri::command]
pub async fn rewind_gui_session(
    session_id: String,
    message_id: String,
    state: State<'_, GuiState>,
) -> Result<GuiSlashCommandResponse, String> {
    if state.runtime.is_querying() {
        return Err("a query is already running; stop it before rewinding".to_string());
    }
    let config =
        crate::commands::config::try_effective_config_for_session(Some(&session_id), &state)?;
    let working_directory = PathBuf::from(&config.working_directory);
    let fresh_context =
        poem_gui_core::query::load_cli_context_for_gui_workspace(&working_directory)
            .map_err(|error| format!("failed to load shared CLI context: {error}"))?;
    let shared_context = state
        .runtime
        .cli_context_for_session(&session_id, fresh_context)?;
    let session_handler = state.runtime.session_handler.clone();

    tokio::task::spawn_blocking(move || {
        let messages = session_handler.get_messages_for_session_checked(&session_id)?;
        let plan = build_gui_rollback_plan(&session_id, &message_id, &messages)?;
        if plan.requires_manual_intervention {
            return Err(format_gui_rollback_warnings(&plan.warnings));
        }
        let index = messages
            .iter()
            .position(|message| message.id == message_id)
            .ok_or_else(|| format!("rewind message not found: {message_id}"))?;
        let retained = messages[..index].to_vec();
        let removed = messages[index..].to_vec();

        let protocol_removed = removed
            .iter()
            .filter(|message| message.status != "command")
            .cloned()
            .map(poem_protocol::Message::from)
            .collect::<Vec<_>>();
        let file_restore = poem_cli::rewind::restore_file_checkpoints_transaction(
            &shared_context.lock(),
            &protocol_removed,
        )
        .map_err(|error| error.to_string())?;
        if let Err(error) = session_handler.replace_messages_for_session(&session_id, retained) {
            let compensation = file_restore.compensate();
            return match compensation {
                Ok(()) => Err(error),
                Err(compensation_error) => Err(format!(
                    "{error}; additionally {compensation_error}"
                )),
            };
        }
        let restored_files = file_restore.changed_file_count();
        let output = format!(
            "Rewound conversation to before the selected message ({} message(s) removed, {restored_files} file(s) restored)",
            removed.len()
        );
        append_command_output(
            &session_handler,
            &session_id,
            "rewind",
            &output,
        )?;
        Ok(GuiSlashCommandResponse {
            output,
            session_id: None,
            refresh_messages: true,
            session_title: None,
            follow_up_prompt: None,
        })
    })
    .await
    .map_err(|error| format!("GUI rewind worker failed: {error}"))?
}

fn build_gui_rollback_plan(
    session_id: &str,
    message_id: &str,
    messages: &[MessageData],
) -> Result<GuiRollbackPlanResponse, String> {
    let index = messages
        .iter()
        .position(|message| message.id == message_id)
        .ok_or_else(|| format!("rewind message not found: {message_id}"))?;
    if messages[index].role != "user" {
        return Err("rewind target must be a user message".to_string());
    }
    let removed = messages[index..]
        .iter()
        .filter(|message| message.status != "command")
        .cloned()
        .map(poem_protocol::Message::from)
        .collect::<Vec<_>>();
    let analysis = poem_cli::rewind::analyze_removed_messages(&removed);
    Ok(GuiRollbackPlanResponse {
        session_id: session_id.to_string(),
        target_message_id: message_id.to_string(),
        removed_message_count: messages.len().saturating_sub(index),
        restorable_file_count: analysis.restorable_file_count,
        warnings: analysis.warnings.iter().map(gui_rollback_warning).collect(),
        requires_manual_intervention: analysis.requires_manual_intervention(),
    })
}

fn gui_rollback_warning(warning: &RollbackWarning) -> GuiRollbackWarning {
    let reversibility = match warning.reversibility {
        RollbackReversibility::Reversible => "reversible",
        RollbackReversibility::ReversibleIfUnchanged => "reversible_if_unchanged",
        RollbackReversibility::Irreversible => "irreversible",
        RollbackReversibility::Unknown => "unknown",
        RollbackReversibility::NotApplicable => "not_applicable",
    };
    GuiRollbackWarning {
        tool_name: warning.tool_name.clone(),
        resource: warning.resource.clone(),
        reason: warning.reason.clone(),
        manual_action: warning.manual_action.clone(),
        reversibility: reversibility.to_string(),
    }
}

fn format_gui_rollback_warnings(warnings: &[GuiRollbackWarning]) -> String {
    let mut lines = vec!["Rollback blocked: manual intervention is required.".to_string()];
    for warning in warnings {
        lines.push(format!(
            "[{}] {} -> {}",
            warning.reversibility, warning.tool_name, warning.resource
        ));
        lines.push(format!("reason: {}", warning.reason));
        lines.push(format!("action: {}", warning.manual_action));
    }
    lines.join("\n")
}

struct HostCommandResult {
    output: String,
    session_title: Option<String>,
    follow_up_prompt: Option<String>,
}

fn run_shared_cli_command(
    context: &mut poem_cli::CliContext,
    command: &str,
    args: &str,
) -> Result<HostCommandResult, String> {
    let output =
        poem_cli::command_kernel::execute_host(context, command, &split_command_args(args)?)
            .map_err(|e| e.to_string())?;
    Ok(HostCommandResult {
        output,
        session_title: None,
        follow_up_prompt: None,
    })
}

fn run_plan(context: &mut poem_cli::CliContext, args: &str) -> Result<HostCommandResult, String> {
    let description = (!args.is_empty()).then_some(args);
    let output = poem_cli::plan::render_plan_for_tui(context, description)
        .map_err(|error| error.to_string())?;
    let follow_up_prompt = output
        .lines()
        .any(|line| line == "should_query=true")
        .then(|| args.to_string());
    Ok(HostCommandResult {
        output,
        session_title: None,
        follow_up_prompt,
    })
}

fn run_rename(
    session_handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
    name: &str,
) -> Result<HostCommandResult, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("rename requires a non-empty session title in the GUI".to_string());
    }
    session_handler.update_title(session_id, name.to_string())?;
    Ok(HostCommandResult {
        output: format!("Session renamed to {name}"),
        session_title: Some(name.to_string()),
        follow_up_prompt: None,
    })
}

fn run_memory(context: &mut poem_cli::CliContext, args: &str) -> Result<HostCommandResult, String> {
    let tokens = split_command_args(args)?;
    let output = poem_cli::command_kernel::execute_host(context, "memory", &tokens)
        .map_err(|error| error.to_string())?;
    Ok(HostCommandResult {
        output,
        session_title: None,
        follow_up_prompt: None,
    })
}

fn run_compact(
    context: &mut poem_cli::CliContext,
    session_handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
    instructions: &str,
) -> Result<HostCommandResult, String> {
    let messages = session_handler.get_messages_for_session(session_id);
    let conversation = messages
        .iter()
        .skip(
            messages
                .iter()
                .rposition(|message| message.status == "context_summary")
                .unwrap_or(0),
        )
        .filter(|message| message.status != "command")
        .cloned()
        .collect::<Vec<_>>();
    let protocol_messages = conversation
        .iter()
        .cloned()
        .map(poem_protocol::Message::from)
        .collect::<Vec<_>>();
    let runtime = poem_cli::compact::resolve_compact_summarize_runtime(context);
    let result = poem_cli::compact::apply_model_backed_compact_messages(
        context,
        runtime.as_ref(),
        protocol_messages,
        (!instructions.is_empty()).then_some(instructions),
    )
    .map_err(|error| error.to_string())?;

    if result.messages.is_empty() {
        return Err(
            "compact produced an empty history; the existing conversation was preserved"
                .to_string(),
        );
    }

    if !result.did_compact {
        return Ok(HostCommandResult {
            output: poem_cli::compact::render_tui_compact_result(&result),
            session_title: None,
            follow_up_prompt: None,
        });
    }

    let split_at = result.recent_start.min(conversation.len());
    let preserved_system = conversation[..split_at]
        .iter()
        .filter(|message| message.role == "system")
        .cloned()
        .collect::<Vec<_>>();
    let marker_index = preserved_system.len();
    let marker = result
        .messages
        .get(marker_index)
        .ok_or_else(|| "compact result did not contain a summary marker".to_string())?;
    if marker.role != MessageRole::System {
        return Err("compact result summary marker was not a system message".to_string());
    }
    // Keep the visible transcript intact. The summary marks the beginning
    // of the effective model context, independently of the display history.
    let mut archived = messages;
    let tail_len = conversation.len().saturating_sub(split_at);
    let insert_at = if tail_len == 0 {
        archived.len()
    } else {
        archived
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, message)| message.status != "command")
            .nth(tail_len - 1)
            .map(|(index, _)| index)
            .unwrap_or(archived.len())
    };
    let mut summary_message = poem_protocol::Message::new(
        MessageRole::System,
        result.messages[..=marker_index]
            .iter()
            .flat_map(|message| message.content.clone())
            .collect(),
    );
    summary_message.is_meta = true;
    summary_message.skill_context = result
        .messages
        .iter()
        .flat_map(|message| message.skill_context.clone())
        .map(|mut binding| {
            binding.expanded_content_revision = None;
            (binding.name.clone(), binding)
        })
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect();
    let mut summary = protocol_message_data(&summary_message);
    summary.status = "context_summary".to_string();
    archived.insert(insert_at, summary);
    session_handler.replace_messages_for_session(session_id, archived)?;
    let id = poem_protocol::SessionId::new(session_id.to_string()).map_err(|e| e.to_string())?;
    poem_cli::context_state::save_query_context_state(context, &id, &result.messages)
        .map_err(|e| e.to_string())?;

    Ok(HostCommandResult {
        output: poem_cli::compact::render_tui_compact_result(&result),
        session_title: None,
        follow_up_prompt: None,
    })
}

fn protocol_message_data(message: &poem_protocol::Message) -> MessageData {
    MessageData {
        is_meta: message.is_meta,
        skill_context: message.skill_context.clone(),
        id: uuid::Uuid::new_v4().to_string(),
        role: match message.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        }
        .to_string(),
        content: message.text_content(),
        content_blocks: message.content.clone(),
        timestamp: chrono::Utc::now().timestamp_millis(),
        status: "complete".to_string(),
        thinking: None,
        process_items: Vec::new(),
        tool_use: None,
        tool_uses: Vec::new(),
        source: None,
    }
}

pub(crate) fn append_command_output(
    session_handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
    _command: &str,
    output: &str,
) -> Result<(), String> {
    append_output(session_handler, session_id, output, false)
}

pub(crate) fn append_control_output(
    session_handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
    _command: &str,
    output: &str,
) -> Result<(), String> {
    append_output(session_handler, session_id, output, true)
}

fn append_output(
    session_handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
    output: &str,
    control: bool,
) -> Result<(), String> {
    if output.trim().is_empty() {
        return Ok(());
    }
    let output = output.to_string();
    session_handler.add_message_to_session(
        session_id,
        MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: if control {
                format!("poem-control-{}", uuid::Uuid::new_v4())
            } else {
                uuid::Uuid::new_v4().to_string()
            },
            role: "system".to_string(),
            content: output.clone(),
            content_blocks: vec![ContentBlock::Text { text: output }],
            timestamp: chrono::Utc::now().timestamp_millis(),
            status: "command".to_string(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        },
    )
}

fn project_restored_session(
    handler: &poem_gui_core::session::SessionHandler,
    context: &poem_cli::CliContext,
    restored: poem_cli::session::RestoredWorkspaceSession,
) -> Result<poem_gui_core::session::SessionData, String> {
    if handler.get_session(restored.session_id.as_str()).is_some() {
        return handler
            .switch_session(restored.session_id.as_str())
            .ok_or_else(|| "session disappeared before switching".into());
    }
    let bundle = match restored.bundle {
        Some(bundle) => bundle,
        None => {
            let transcript = poem_session::Transcript::from_messages(&restored.messages)
                .map_err(|e| e.to_string())?;
            let mut bundle = poem_session::SessionBundleV1::new(&restored.session_id, transcript);
            bundle.metadata = serde_json::json!({ "workingDirectory": context.workspace_root.to_string_lossy(), "title": restored.summary.lines().next().unwrap_or("Resumed conversation") });
            poem_session::SessionBundleEnvelope::seal(bundle).map_err(|e| e.to_string())?
        }
    };
    handler.import_session_bundle(&bundle.to_json().map_err(|e| e.to_string())?)
}

fn inject_gui_session_paths(
    context: &mut poem_cli::CliContext,
    working_directory: &std::path::Path,
    session_id: &str,
) {
    let transcript = poem_config::cache_migration::workspace_state_directory(&working_directory)
        .join("sessions")
        .join(session_id)
        .join("transcript.poemai.txt");
    context
        .config
        .insert("currentSessionId".to_string(), session_id.to_string());
    context.config.insert(
        "currentTranscriptPath".to_string(),
        transcript.to_string_lossy().to_string(),
    );
}

fn strip_host_control_lines(output: &str) -> String {
    output
        .lines()
        .filter(|line| *line != "should_query=true" && !line.starts_with("description="))
        .collect::<Vec<_>>()
        .join("\n")
}

fn split_command_args(input: &str) -> Result<Vec<String>, String> {
    poem_cli::parse_command_arguments(input)
}

#[tauri::command]
pub fn list_gui_slash_commands(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<GuiCommandInfo>, String> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)?;
    let context = poem_gui_core::query::load_cli_context_for_gui_workspace(&PathBuf::from(
        config.working_directory,
    ))
    .map_err(|e| e.to_string())?;
    let mut commands: Vec<_> = poem_cli::tui_app::shared_slash_registry(&context)
        .list()
        .into_iter()
        .map(|item| GuiCommandInfo {
            name: item.name,
            description: item.description,
            aliases: item.aliases,
            plugin: false,
            binding: None,
        })
        .collect();
    commands.extend(
        plugin_slash_commands(&context)
            .into_iter()
            .map(|(name, skill)| {
                let binding = poem_cli::plugin_command_binding::PluginCommandBinding::capture(
                    &context,
                    session_id.as_deref(),
                    &skill,
                )
                .map_err(|error| error.to_string())?;
                Ok(GuiCommandInfo {
                    name,
                    description: skill.description,
                    aliases: Vec::new(),
                    plugin: true,
                    binding: Some(binding),
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
    );
    Ok(commands)
}

/// Discovery reads declarations only; it never starts executable plugins or MCP.
/// Canonical names remain available when a short alias is ambiguous.
fn plugin_slash_commands(context: &poem_cli::CliContext) -> Vec<(String, poem_skills::Skill)> {
    poem_cli::runtime::plugin_user_command_candidates(context)
}

#[cfg(test)]
fn plugin_command_candidates(skills: Vec<poem_skills::Skill>) -> Vec<(String, poem_skills::Skill)> {
    poem_cli::runtime::plugin_command_candidates(skills)
}
#[derive(Serialize)]
pub struct GuiCommandInfo {
    name: String,
    description: String,
    aliases: Vec<String>,
    plugin: bool,
    binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_command_aliases_are_unique_and_declarations_only() {
        fn command(name: &str) -> poem_skills::Skill {
            let mut skill =
                poem_skills::Skill::parse_skill_md_with_name("Office command", Some(name)).unwrap();
            skill.plugin = Some(poem_skills::SkillPluginMetadata {
                runtime_command_binding: None,
                command_mcp_servers: Vec::new(),
                source_revision: None,
                root: "unused".into(),
                source: None,
                data_dir: None,
                user_config: Vec::new(),
            });
            skill
        }
        let first = command("suite:office");
        let commands = plugin_command_candidates(vec![first.clone()]);
        assert!(commands.iter().any(|(name, _)| name == "office"));
        assert!(commands.iter().any(|(name, _)| name == "suite:office"));
        let commands = plugin_command_candidates(vec![first.clone(), command("other:office")]);
        assert!(!commands.iter().any(|(name, _)| name == "office"));
        assert_eq!(commands.len(), 2);
        let mut disabled = first.clone();
        disabled.is_enabled = false;
        let mut hidden = first;
        hidden.user_invocable = false;
        assert!(plugin_command_candidates(vec![disabled, hidden, command("bad name")]).is_empty());
        let mut ordinary =
            poem_skills::Skill::parse_skill_md_with_name("Local skill", Some("OFFICE")).unwrap();
        ordinary.plugin = None;
        let candidates = plugin_command_candidates(vec![ordinary, command("suite:office")]);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0, "suite:office");
        assert!(
            plugin_command_candidates(vec![command("suite@market:office")])
                .iter()
                .any(|(name, _)| name == "suite@market:office")
        );
    }

    #[test]
    fn split_command_args_preserves_quoted_values_and_windows_paths() {
        assert_eq!(
            split_command_args(r#"put key "two words" C:\work\src"#).unwrap(),
            vec!["put", "key", "two words", r"C:\work\src"]
        );
    }

    #[test]
    fn shared_resume_projection_keeps_all_messages_and_original_transcript() {
        use poem_session::{FileSessionStore, SessionStore, Transcript};
        let root = std::env::temp_dir().join(format!("poem-gui-resume-{}", uuid::Uuid::new_v4()));
        let context = poem_cli::CliContext::snapshot().with_workspace_root(&root);
        let id = poem_protocol::SessionId::new("shared-resume").unwrap();
        let messages = vec![
            poem_protocol::Message::text(MessageRole::User, "retry"),
            poem_protocol::Message::text(MessageRole::Assistant, "first"),
            poem_protocol::Message::text(MessageRole::User, "retry"),
            poem_protocol::Message::text(MessageRole::Assistant, "second"),
        ];
        let store = FileSessionStore::new(root.join(".poemai/sessions"));
        store
            .save_transcript(&id, &Transcript::from_messages(&messages).unwrap())
            .unwrap();
        let original = store.load_transcript_text(&id).unwrap();
        let handler = poem_gui_core::session::SessionHandler::new(root.join("gui-data"));
        handler.set_poemai_working_directory(&root);
        let restored = poem_cli::session::restore_workspace_session(&context, id.as_str()).unwrap();
        let projected = project_restored_session(&handler, &context, restored).unwrap();
        assert_eq!(projected.id, id.as_str());
        assert_eq!(projected.messages.len(), 4);
        assert_eq!(store.load_transcript_text(&id).unwrap(), original);
        std::fs::remove_dir_all(root).unwrap();
    }
}
