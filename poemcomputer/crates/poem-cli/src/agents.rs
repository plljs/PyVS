//! 代理管理命令。

use crate::{CliContext, CliError, runtime};
use poem_agent::{
    AgentDefinition, AgentDefinitionSource, resolve_active_agent_definitions,
    resolve_agent_overrides_for_display, sort_agents_by_display_name,
};
use poem_i18n::{t, t_with_params};

/// 渲染代理列表命令输出。
///
/// `context` 是 CLI 上下文。
pub fn render_agents_list(context: &CliContext) -> Result<String, CliError> {
    let all_agents = runtime::load_all_agent_definitions_for_runtime(context);
    let active_agents = resolve_active_agent_definitions(&all_agents);
    Ok(render_resolved_agents_list_like_ts(
        &all_agents,
        &active_agents,
    ))
}

fn render_resolved_agents_list_like_ts(
    all_agents: &[AgentDefinition],
    active_agents: &[AgentDefinition],
) -> String {
    let resolved_agents = resolve_agent_overrides_for_display(all_agents, active_agents);
    let mut lines = Vec::new();
    let mut total_active = 0usize;

    for (label, source) in agent_source_groups_like_ts() {
        let mut group_agents = resolved_agents
            .iter()
            .filter(|agent| agent.agent.source == *source)
            .cloned()
            .collect::<Vec<_>>();
        sort_agents_by_display_name(&mut group_agents);

        if group_agents.is_empty() {
            continue;
        }

        lines.push(format!("{label}:"));
        for agent in group_agents {
            if let Some(overridden_by) = agent.overridden_by {
                lines.push(format!(
                    "  (shadowed by {}) {}",
                    overridden_by.override_source_label(),
                    format_agent_like_ts(&agent.agent)
                ));
            } else {
                lines.push(format!("  {}", format_agent_like_ts(&agent.agent)));
                total_active += 1;
            }
        }
        lines.push(String::new());
    }

    if lines.is_empty() {
        t("cli.agents.none")
    } else {
        format!(
            "{total_active} active agents\n\n{}",
            lines.join("\n").trim_end()
        )
    }
}

fn agent_source_groups_like_ts() -> &'static [(&'static str, AgentDefinitionSource)] {
    &[
        ("User agents", AgentDefinitionSource::UserSettings),
        ("Project agents", AgentDefinitionSource::ProjectSettings),
        ("Local agents", AgentDefinitionSource::LocalSettings),
        ("Managed agents", AgentDefinitionSource::PolicySettings),
        ("Plugin agents", AgentDefinitionSource::Plugin),
        ("CLI arg agents", AgentDefinitionSource::FlagSettings),
        ("Built-in agents", AgentDefinitionSource::BuiltIn),
    ]
}

fn format_agent_like_ts(agent: &AgentDefinition) -> String {
    let mut parts = vec![agent.agent_type.clone()];
    if let Some(model) = resolve_agent_model_display_like_ts(agent) {
        parts.push(model);
    }
    if let Some(memory) = &agent.memory {
        parts.push(format!("{memory} memory"));
    }
    parts.join(" · ")
}

fn resolve_agent_model_display_like_ts(agent: &AgentDefinition) -> Option<String> {
    let model = agent.model.as_deref().unwrap_or("inherit");
    if model.is_empty() {
        None
    } else {
        Some(model.to_string())
    }
}

/// 渲染多 Agent team 命令。
///
/// 旧 TS `/agents` 打开 AgentsMenu；真实后台 subagent/team 启动由 TUI runtime 注入。
/// 顶层 CLI 没有该 runtime 时不能创建硬编码演示团队。
pub fn render_agents_team(context: &CliContext) -> Result<String, CliError> {
    hydrate_durable_agent_sessions(context)?;
    let sessions = context.session_agent_state.all_session_handles();
    if sessions.is_empty() {
        return Ok("0 agent sessions".to_string());
    }
    let mut lines = vec![format!("{} agent sessions", sessions.len())];
    for (session_id, handles) in sessions {
        let snapshot = handles
            .supervisor
            .snapshot()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.readAgentTeamStatusFailed",
                    &[
                        ("session_id", &session_id.to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        let running = snapshot.runs.iter().filter(|run| run.is_running()).count();
        lines.push(String::new());
        lines.push(format!(
            "session {session_id}: agents={} running={} events={}",
            snapshot.runs.len(),
            running,
            snapshot.events.len()
        ));
        for run in snapshot.runs {
            lines.push(format!(
                "  {} · {} · {} · progress={} · unread={} · sent={} · pending={}",
                run.spec.id.as_str(),
                run.spec.role,
                run.status.as_legacy_str(),
                run.progress_percent(),
                run.inbox.len(),
                run.outbox.len(),
                run.pending_messages.len()
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// Rehydrate session-level durable supervisors from workspace session metadata.
///
/// GUI/TUI status views call this after process restart because the in-memory
/// registry is intentionally empty in a new process. The operation is
/// idempotent: `handles_for_session` reuses an existing handle and the durable
/// supervisor replays its journal exactly once per opened session.
pub fn hydrate_durable_agent_sessions(context: &CliContext) -> Result<(), CliError> {
    let sessions_root =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions");
    hydrate_durable_agent_sessions_at_root(context, &sessions_root)
}
pub fn hydrate_durable_agent_sessions_at_root(
    context: &CliContext,
    sessions_root: &std::path::Path,
) -> Result<(), CliError> {
    let entries = match std::fs::read_dir(sessions_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.readDurableAgentSessionDirFailed",
                    &[
                        ("path", &sessions_root.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    };
    let mut first_error = None;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
            continue;
        }
        let Some(session_name) = entry.file_name().to_str().map(ToString::to_string) else {
            continue;
        };
        let Ok(session_id) = poem_protocol::SessionId::new(session_name) else {
            continue;
        };
        if poem_session::root_registry::is_deleted(session_id.as_str())
            || crate::subagent_transcript::owner_for_task_snapshot(
                &entry.path().join("tasks/tasks.json"),
            )
            .as_deref()
            .is_some_and(poem_session::root_registry::is_deleted)
        {
            continue;
        }
        let tasks_root = entry.path().join("tasks");
        let legacy_tasks_root = entry.path().join("tool-results").join("tasks");
        let tasks_root = if tasks_root.join("agent-supervisor.jsonl").is_file() {
            tasks_root
        } else if legacy_tasks_root.join("agent-supervisor.jsonl").is_file() {
            legacy_tasks_root
        } else {
            continue;
        };
        if let Err(reason) = context
            .session_agent_state
            .handles_for_session(&session_id, tasks_root)
        {
            first_error.get_or_insert_with(|| CliError::Config {
                reason: t_with_params(
                    "cli.restoreDurableAgentSessionFailed",
                    &[("session_id", session_id.as_str()), ("reason", &reason)],
                ),
            });
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// 渲染代理信息命令输出。
///
/// `context` 是 CLI 上下文；`agent_id` 是代理 ID。
pub fn render_agent_info(context: &CliContext, agent_id: &str) -> Result<String, CliError> {
    if agent_id.is_empty() {
        return Err(CliError::Config {
            reason: t_with_params("cli.agentIdCannotBeEmpty", &[]),
        });
    }
    let all_agents = runtime::load_all_agent_definitions_for_runtime(context);
    let active_agents = resolve_active_agent_definitions(&all_agents);
    let Some(agent) = active_agents
        .iter()
        .find(|agent| agent.agent_type == agent_id)
    else {
        return Err(CliError::Config {
            reason: t_with_params("cli.agents.notFound", &[("agent_id", agent_id)]),
        });
    };
    Ok(format!(
        "agent_info: found\nagent_id={}\nsource={:?}\nmodel={}\ntools={}\nmemory={}",
        agent.agent_type,
        agent.source,
        agent.model.as_deref().unwrap_or("inherit"),
        agent.tools.as_ref().map(Vec::len).unwrap_or(0),
        agent.memory.as_deref().unwrap_or("<none>")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_agent::AgentEffort;

    fn definition(
        agent_type: &str,
        source: AgentDefinitionSource,
        model: Option<&str>,
        memory: Option<&str>,
    ) -> AgentDefinition {
        AgentDefinition {
            agent_type: agent_type.to_string(),
            when_to_use: format!("use {agent_type}"),
            tools: None,
            disallowed_tools: None,
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            required_mcp_servers: Vec::new(),
            hooks: None,
            source,
            filename: None,
            base_dir: None,
            color: None,
            model: model.map(ToString::to_string),
            effort: None::<AgentEffort>,
            permission_mode: None,
            max_turns: None,
            background: None,
            memory: memory.map(ToString::to_string),
            isolation: None,
            initial_prompt: None,
            system_prompt: format!("{agent_type} prompt"),
            plugin: None,
        }
    }

    #[test]
    fn agents_list_renderer_matches_ts_empty_state() {
        assert_eq!(
            render_resolved_agents_list_like_ts(&[], &[]),
            "No agents found."
        );
    }

    #[test]
    fn agents_list_renderer_groups_sorts_and_counts_active_like_ts() {
        let all_agents = vec![
            definition("zeta", AgentDefinitionSource::BuiltIn, None, None),
            definition(
                "reviewer",
                AgentDefinitionSource::ProjectSettings,
                Some("sonnet"),
                Some("project"),
            ),
            definition("Alpha", AgentDefinitionSource::UserSettings, None, None),
            definition(
                "beta",
                AgentDefinitionSource::UserSettings,
                Some("haiku"),
                None,
            ),
            definition(
                "policy",
                AgentDefinitionSource::PolicySettings,
                Some("opus"),
                None,
            ),
        ];
        let active_agents = resolve_active_agent_definitions(&all_agents);

        let result = render_resolved_agents_list_like_ts(&all_agents, &active_agents);

        assert_eq!(
            result,
            "5 active agents\n\nUser agents:\n  Alpha · inherit\n  beta · haiku\n\nProject agents:\n  reviewer · sonnet · project memory\n\nManaged agents:\n  policy · opus\n\nBuilt-in agents:\n  zeta · inherit"
        );
    }

    #[test]
    fn agents_list_renderer_marks_shadowed_agents_and_excludes_them_from_count_like_ts() {
        let all_agents = vec![
            definition(
                "worker",
                AgentDefinitionSource::UserSettings,
                Some("haiku"),
                None,
            ),
            definition(
                "worker",
                AgentDefinitionSource::LocalSettings,
                Some("sonnet"),
                Some("local"),
            ),
            definition(
                "worker",
                AgentDefinitionSource::LocalSettings,
                Some("opus"),
                None,
            ),
            definition("plugin-one", AgentDefinitionSource::Plugin, None, None),
        ];
        let active_agents = resolve_active_agent_definitions(&all_agents);

        let result = render_resolved_agents_list_like_ts(&all_agents, &active_agents);

        assert_eq!(
            result,
            "2 active agents\n\nUser agents:\n  worker · haiku\n\nLocal agents:\n  (shadowed by user) worker · sonnet · local memory\n\nPlugin agents:\n  plugin-one · inherit"
        );
    }

    #[test]
    fn agents_list_renderer_uses_ts_override_labels_and_deduplicates_same_source() {
        let all_agents = vec![
            definition(
                "auditor",
                AgentDefinitionSource::UserSettings,
                Some("haiku"),
                None,
            ),
            definition(
                "auditor",
                AgentDefinitionSource::PolicySettings,
                Some("opus"),
                None,
            ),
            definition(
                "runner",
                AgentDefinitionSource::ProjectSettings,
                Some("sonnet"),
                None,
            ),
            definition(
                "runner",
                AgentDefinitionSource::ProjectSettings,
                Some("opus"),
                None,
            ),
            definition(
                "runner",
                AgentDefinitionSource::FlagSettings,
                Some("haiku"),
                None,
            ),
        ];
        let active_agents = resolve_active_agent_definitions(&all_agents);

        let result = render_resolved_agents_list_like_ts(&all_agents, &active_agents);

        assert_eq!(
            result,
            "2 active agents\n\nUser agents:\n  (shadowed by managed) auditor · haiku\n\nProject agents:\n  (shadowed by cli arg) runner · sonnet\n\nManaged agents:\n  auditor · opus\n\nCLI arg agents:\n  runner · haiku"
        );
        assert!(!result.ends_with('\n'));
        assert!(!result.contains("runner · opus"));
    }

    #[test]
    fn agents_list_uses_runtime_definitions_in_ts_format() {
        let context = CliContext::snapshot();
        let result = render_agents_list(&context).unwrap();
        let count = crate::runtime::load_agent_definitions_for_runtime(&context).len();
        assert!(result.starts_with(&format!("{count} active agents\n\nBuilt-in agents:")));
        assert!(result.contains("  general-purpose · inherit"));
        assert!(result.contains("  poem-code-guide · haiku"));
        assert!(result.contains("  statusline-setup · sonnet"));
    }

    #[test]
    fn agents_team_reports_empty_real_runtime_without_demo_data() {
        let context = CliContext::snapshot();
        let output = render_agents_team(&context).unwrap();
        assert_eq!(output, "0 agent sessions");
        assert!(!output.contains("lead"));
        assert!(!output.contains("reviewer"));
    }

    #[test]
    fn durable_agent_recovery_keeps_valid_sessions_when_a_neighbor_is_corrupt() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-recovery-{}", uuid::Uuid::new_v4()));
        let sessions =
            poem_config::cache_migration::workspace_state_directory(&root).join("sessions");
        let broken = sessions.join("broken").join("tasks");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("agent-supervisor.jsonl"), "invalid journal\n").unwrap();
        let session_id = poem_protocol::SessionId::new("valid-parent").unwrap();
        {
            let registry = crate::session_agent_state::SessionAgentStateRegistry::default();
            let handles = registry
                .handles_for_session(&session_id, sessions.join("valid-parent").join("tasks"))
                .unwrap();
            handles
                .control_plane
                .launch(
                    "launch-valid",
                    None,
                    poem_agent::AgentSpec {
                        id: poem_agent::AgentId::new("reader").unwrap(),
                        role: "general-purpose".into(),
                        prompt: "read".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let context = CliContext::snapshot().with_workspace_root(root.clone());
        assert!(hydrate_durable_agent_sessions(&context).is_err());
        let handles = context
            .session_agent_state
            .existing_handles_for_session(&session_id)
            .unwrap();
        assert_eq!(handles.supervisor.snapshot().unwrap().runs.len(), 1);
        assert_eq!(
            std::fs::read_to_string(broken.join("agent-supervisor.jsonl")).unwrap(),
            "invalid journal\n"
        );
        drop(handles);
        drop(context);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn agent_info_rejects_empty() {
        let context = CliContext::snapshot();
        assert!(render_agent_info(&context, "").is_err());
    }

    #[test]
    fn agent_info_reads_real_agent_definition() {
        let context = CliContext::snapshot();
        let result = render_agent_info(&context, "general-purpose").unwrap();
        assert!(result.contains("agent_info: found"));
        assert!(result.contains("agent_id=general-purpose"));
        assert!(result.contains("source=BuiltIn"));
    }

    #[test]
    fn agent_info_rejects_missing_agent_instead_of_echoing_id() {
        let context = CliContext::snapshot();
        let error = render_agent_info(&context, "agent-1").unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
        assert!(error.to_string().contains("agent not found"));
    }
}
