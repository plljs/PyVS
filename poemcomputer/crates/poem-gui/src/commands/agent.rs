//! Agent 命令 - Agent 信息和管理

use poem_agent::{AgentDefinition, AgentDefinitionSource};
use poem_cli::agent_authoring::{
    AgentCreateFinalAgentDraft, AgentCreateValidationResult, GenerateAgentRequest,
};
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::GuiState;
use crate::error::GuiError;

/// Agent 信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub agent_type: String,
    pub description: String,
    pub capabilities: Vec<String>,
    pub role: String,
    pub status: String,
    pub can_delete: bool,
}

/// Agent 状态信息 - Phase 5 扩展
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStatus {
    pub id: String,
    pub name: String,
    pub status: String,
    pub current_task: Option<String>,
    pub progress: Option<AgentProgress>,
    pub started_at: Option<i64>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub unread_count: usize,
    #[serde(default)]
    pub pending_messages: usize,
    #[serde(default)]
    pub backgrounded: bool,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Agent 进度信息 - Phase 5 新增
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProgress {
    pub tool_use_count: u32,
    pub token_count: u64,
    pub last_activity: String,
    pub recent_activities: Vec<String>,
}

/// Agent 详情，供 GUI 详情弹窗展示。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDetail {
    pub status: AgentStatus,
    pub related_tasks: Vec<crate::commands::task::Task>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateAgentAuthoringRequest {
    pub user_prompt: String,
    #[serde(default)]
    pub existing_identifiers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentAuthoringSaveResult {
    pub agent: AgentInfo,
    pub file_path: String,
}

/// GUI 设置页提交的运行时 Agent 覆盖内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentOverrideDraft {
    pub agent_id: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub use_session_model: bool,
    pub system_prompt: String,
}

fn from_bridge_status(status: crate::agent_bridge::GuiAgentStatus) -> AgentStatus {
    AgentStatus {
        id: status.id,
        name: status.name,
        status: status.status,
        current_task: status.current_task,
        progress: status.progress.map(|progress| AgentProgress {
            tool_use_count: progress.tool_use_count,
            token_count: progress.token_count,
            last_activity: progress.last_activity,
            recent_activities: progress.recent_activities,
        }),
        started_at: status.started_at,
        role: status.role,
        output: status.output,
        error: status.error,
        unread_count: status.unread_count,
        pending_messages: status.pending_messages,
        backgrounded: status.backgrounded,
        session_id: status.session_id,
    }
}

/// 获取 Agent 列表。
///
/// Agent 定义由共享的 TUI/CLI 运行时拥有。GUI 将活跃运行时定义映射为 UI 行，
/// 不维护私有 agent 目录。
#[tauri::command]
pub fn list_agents(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<AgentInfo>, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error)
            })?;
    agent_infos_for_config(&config)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))
}

fn agent_infos_for_config(
    config: &crate::commands::config::AppConfig,
) -> Result<Vec<AgentInfo>, String> {
    Ok(try_runtime_agent_definitions(config)?
        .into_iter()
        .map(agent_info_from_definition)
        .collect())
}

pub(crate) fn try_runtime_agent_definitions(
    config: &crate::commands::config::AppConfig,
) -> Result<Vec<AgentDefinition>, String> {
    let context = crate::commands::config::cli_context_for_app_config(config)?;
    Ok(poem_cli::runtime::load_agent_definitions_for_runtime(
        &context,
    ))
}

fn agent_info_from_definition(agent: AgentDefinition) -> AgentInfo {
    let id = agent.agent_type.clone();
    let source = agent_definition_source_label(&agent.source).to_string();
    let capabilities = agent_definition_capabilities(&agent);
    let role = agent_definition_role(&agent);
    let (name, description) = localized_agent_presentation(&agent);
    AgentInfo {
        id: id.clone(),
        name,
        agent_type: source,
        description,
        capabilities,
        role,
        status: "available".to_string(),
        can_delete: matches!(
            agent.source,
            AgentDefinitionSource::UserSettings
                | AgentDefinitionSource::ProjectSettings
                | AgentDefinitionSource::LocalSettings
        ),
    }
}

fn localized_agent_presentation(agent: &AgentDefinition) -> (String, String) {
    if let Some(skill) = agent.agent_type.strip_prefix("builtin-skill-") {
        return (
            crate::commands::config::localized_runtime_agent_name(&agent.agent_type),
            poem_i18n::t_with_params("gui.text.bf6c2444177e", &[("p0", &format!("{skill}"))]),
        );
    }
    if let Some(server) = agent.agent_type.strip_prefix("builtin-mcp-") {
        return (
            crate::commands::config::localized_runtime_agent_name(&agent.agent_type),
            poem_i18n::t_with_params("gui.text.02ba6fe4e6ef", &[("p0", &format!("{server}"))]),
        );
    }
    let name = match agent.agent_type.as_str() {
        "general-purpose" => poem_i18n::t("agentCatalog.name.generalPurpose"),
        "statusline-setup" => poem_i18n::t("agentCatalog.name.statuslineSetup"),
        "poem-code-guide" => poem_i18n::t("agentCatalog.name.poemGuide"),
        _ => return (agent.agent_type.clone(), agent.when_to_use.clone()),
    };
    (name.to_string(), agent.when_to_use.clone())
}

fn agent_definition_source_label(source: &AgentDefinitionSource) -> &'static str {
    match source {
        AgentDefinitionSource::UserSettings => "user",
        AgentDefinitionSource::ProjectSettings => "project",
        AgentDefinitionSource::LocalSettings => "local",
        AgentDefinitionSource::PolicySettings => "managed",
        AgentDefinitionSource::Plugin => "plugin",
        AgentDefinitionSource::FlagSettings => "cli-arg",
        AgentDefinitionSource::BuiltIn => "builtin",
    }
}

fn agent_definition_role(agent: &AgentDefinition) -> String {
    let mut parts = vec![agent_definition_source_label(&agent.source).to_string()];
    if let Some(model) = agent
        .model
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(model.to_string());
    } else {
        parts.push("inherit".to_string());
    }
    if let Some(memory) = agent
        .memory
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(format!("{memory} memory"));
    }
    parts.join(" · ")
}

fn agent_definition_capabilities(agent: &AgentDefinition) -> Vec<String> {
    let mut capabilities = Vec::new();
    if let Some(tools) = &agent.tools
        && !tools.is_empty()
    {
        capabilities.push(format!("tools: {}", tools.len()));
    }
    if !agent.skills.is_empty() {
        capabilities.push(format!("skills: {}", agent.skills.len()));
    }
    if !agent.mcp_servers.is_empty() {
        capabilities.push(format!("mcp: {}", agent.mcp_servers.len()));
    }
    if let Some(permission_mode) = agent
        .permission_mode
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        capabilities.push(format!("permission: {permission_mode}"));
    }
    if capabilities.is_empty() {
        capabilities.push("runtime agent".to_string());
    }
    capabilities
}

fn agent_authoring_tools_for_workspace(working_directory: &str) -> Result<Vec<String>, String> {
    let registry =
        poem_tools::ToolRegistry::with_workspace_tools(std::path::PathBuf::from(working_directory))
            .map_err(|error| {
                t_with_params(
                    "gui.loadAgentAvailableToolsFailed",
                    &[("error", &error.to_string())],
                )
            })?;
    Ok(registry
        .tool_names()
        .into_iter()
        .map(ToString::to_string)
        .filter(|tool| agent_authoring_tool_allowed(tool))
        .collect())
}

fn agent_authoring_tool_allowed(tool: &str) -> bool {
    if tool.starts_with("mcp__") {
        return true;
    }
    if tool == "Agent" {
        return std::env::var("USER_TYPE").ok().as_deref() == Some("ant");
    }
    !matches!(
        tool,
        "TaskOutput"
            | "ExitPlanMode"
            | "EnterPlanMode"
            | "AskUserQuestion"
            | "TaskStop"
            | "Workflow"
    )
}

fn agent_authoring_source_from_definition(
    source: AgentDefinitionSource,
) -> poem_cli::agent_authoring::AgentSourceForValidation {
    match source {
        AgentDefinitionSource::UserSettings => {
            poem_cli::agent_authoring::AgentSourceForValidation::UserSettings
        }
        AgentDefinitionSource::ProjectSettings => {
            poem_cli::agent_authoring::AgentSourceForValidation::ProjectSettings
        }
        AgentDefinitionSource::LocalSettings => {
            poem_cli::agent_authoring::AgentSourceForValidation::LocalSettings
        }
        AgentDefinitionSource::PolicySettings => {
            poem_cli::agent_authoring::AgentSourceForValidation::PolicySettings
        }
        AgentDefinitionSource::Plugin => {
            poem_cli::agent_authoring::AgentSourceForValidation::Plugin
        }
        AgentDefinitionSource::FlagSettings => {
            poem_cli::agent_authoring::AgentSourceForValidation::FlagSettings
        }
        AgentDefinitionSource::BuiltIn => {
            poem_cli::agent_authoring::AgentSourceForValidation::BuiltIn
        }
    }
}

/// 获取指定 Agent 信息（真实实现）
#[tauri::command]
pub fn get_agent(
    agent_id: String,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AgentInfo, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error)
            })?;
    agent_infos_for_config(&config)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))?
        .into_iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| GuiError::coded("gui.agent.not_found", "gui.agent.notFound", agent_id))
}

#[tauri::command]
pub fn build_generate_agent_request(
    request: GenerateAgentAuthoringRequest,
) -> Result<GenerateAgentRequest, GuiError> {
    let prompt = request.user_prompt.trim();
    if prompt.is_empty() {
        return Err(GuiError::coded(
            "gui.agent.prompt_required",
            "gui.agent.promptRequired",
            "Agent generation prompt is required",
        ));
    }
    Ok(poem_cli::agent_authoring::build_generate_agent_request(
        prompt,
        &request.existing_identifiers,
    ))
}

#[tauri::command]
pub fn validate_agent_draft(
    draft: AgentCreateFinalAgentDraft,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AgentCreateValidationResult, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded(
                    "gui.agent.validation_failed",
                    "gui.agent.validationFailed",
                    error,
                )
            })?;
    validate_agent_draft_for_config(&draft, &config).map_err(|error| {
        GuiError::coded(
            "gui.agent.validation_failed",
            "gui.agent.validationFailed",
            error,
        )
    })
}

fn validate_agent_draft_for_config(
    draft: &AgentCreateFinalAgentDraft,
    config: &crate::commands::config::AppConfig,
) -> Result<AgentCreateValidationResult, String> {
    let available_tools = agent_authoring_tools_for_workspace(&config.working_directory)?;
    let existing_agents = try_runtime_agent_definitions(config)?
        .into_iter()
        .map(
            |agent| poem_cli::agent_authoring::ExistingAgentForValidation {
                agent_type: agent.agent_type,
                source: agent_authoring_source_from_definition(agent.source),
            },
        )
        .collect::<Vec<_>>();
    Ok(poem_cli::agent_authoring::validate_agent_create_draft(
        draft,
        &available_tools,
        &existing_agents,
    ))
}

#[tauri::command]
pub fn save_created_agent(
    draft: AgentCreateFinalAgentDraft,
    session_id: Option<String>,
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AgentAuthoringSaveResult, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.agent.save_failed", "gui.agent.saveFailed", error)
            })?;
    ensure_authoring_workspace(&config, working_directory.as_deref())?;
    let workspace_root = std::path::PathBuf::from(&config.working_directory);
    let validation = validate_agent_draft_for_config(&draft, &config).map_err(|error| {
        GuiError::coded(
            "gui.agent.validation_failed",
            "gui.agent.validationFailed",
            error,
        )
    })?;
    if !validation.errors.is_empty() {
        return Err(GuiError::coded(
            "gui.agent.validation_failed",
            "gui.agent.validationFailed",
            validation.errors.join("; "),
        ));
    }
    let file_path = poem_cli::agent_authoring::new_agent_file_path(&draft, &workspace_root);
    let agent = poem_cli::agent_authoring::save_created_agent_file(&draft, &workspace_root)
        .map_err(|error| {
            GuiError::coded(
                "gui.agent.save_failed",
                "gui.agent.saveFailed",
                error.to_string(),
            )
        })?;
    Ok(AgentAuthoringSaveResult {
        agent: agent_info_from_definition(agent),
        file_path: file_path.display().to_string(),
    })
}

#[tauri::command]
pub fn delete_agent_definition(
    agent_id: String,
    session_id: Option<String>,
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.agent.save_failed", "gui.agent.saveFailed", error)
            })?;
    ensure_authoring_workspace(&config, working_directory.as_deref())?;
    let workspace_root = std::path::PathBuf::from(&config.working_directory);
    let agent = try_runtime_agent_definitions(&config)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))?
        .into_iter()
        .find(|agent| agent.agent_type == agent_id)
        .ok_or_else(|| GuiError::coded("gui.agent.not_found", "gui.agent.notFound", agent_id))?;
    if !matches!(
        agent.source,
        AgentDefinitionSource::UserSettings
            | AgentDefinitionSource::ProjectSettings
            | AgentDefinitionSource::LocalSettings
    ) {
        return Err(GuiError::coded(
            "gui.agent.save_failed",
            "gui.agent.saveFailed",
            "Only user and workspace Agent files can be deleted",
        ));
    }
    poem_cli::agent_authoring::delete_agent_file(&agent, &workspace_root).map_err(|error| {
        GuiError::coded(
            "gui.agent.save_failed",
            "gui.agent.saveFailed",
            error.to_string(),
        )
    })
}

fn ensure_authoring_workspace(
    config: &crate::commands::config::AppConfig,
    expected: Option<&str>,
) -> Result<(), GuiError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let fail =
        |detail: String| GuiError::coded("gui.agent.save_failed", "gui.agent.saveFailed", detail);
    let expected = std::fs::canonicalize(expected).map_err(|error| fail(error.to_string()))?;
    let actual = std::fs::canonicalize(&config.working_directory)
        .map_err(|error| fail(error.to_string()))?;
    if expected != actual {
        return Err(fail(
            "Agent workspace changed; reload before retrying".into(),
        ));
    }
    Ok(())
}

/// 保存用户级 Agent 覆盖。能力声明从当前解析结果复制，确保 Skill/MCP 专用
/// Agent 在编辑模型或提示词后仍绑定原来的内置能力。
#[tauri::command]
pub fn save_agent_override(
    draft: AgentOverrideDraft,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AgentAuthoringSaveResult, GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
            .map_err(|error| {
                GuiError::coded("gui.agent.save_failed", "gui.agent.saveFailed", error)
            })?;
    let mut agent = try_runtime_agent_definitions(&config)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))?
        .into_iter()
        .find(|agent| agent.agent_type == draft.agent_id)
        .ok_or_else(|| {
            GuiError::coded("gui.agent.not_found", "gui.agent.notFound", &draft.agent_id)
        })?;
    if draft.system_prompt.trim().is_empty() {
        return Err(GuiError::coded(
            "gui.agent.validation_failed",
            "gui.agent.validationFailed",
            "System prompt is required",
        ));
    }
    agent.source = AgentDefinitionSource::UserSettings;
    agent.filename = Some(agent.agent_type.clone());
    agent.base_dir = Some(
        poem_cli::agent_authoring::default_config_home_dir()
            .join("agents")
            .display()
            .to_string(),
    );
    agent.model = if draft.use_session_model {
        None
    } else {
        draft.model.filter(|model| !model.trim().is_empty())
    };
    agent.system_prompt = draft.system_prompt.trim().to_string();
    let file_path = poem_cli::agent_authoring::save_user_agent_override_file(&agent)
        .map_err(|error| GuiError::coded("gui.agent.save_failed", "gui.agent.saveFailed", error))?;
    Ok(AgentAuthoringSaveResult {
        agent: agent_info_from_definition(agent),
        file_path: file_path.display().to_string(),
    })
}

/// 获取 Agent 状态列表
#[tauri::command]
pub async fn list_agent_status(state: State<'_, GuiState>) -> Result<Vec<AgentStatus>, GuiError> {
    let bridge_statuses = state.agent_bridge.statuses(true).await;
    if !bridge_statuses.is_empty() {
        return Ok(bridge_statuses
            .into_iter()
            .map(from_bridge_status)
            .collect());
    }

    let config = crate::commands::config::try_effective_config_for_session(None, &state)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))?;
    Ok(agent_infos_for_config(&config)
        .map_err(|error| GuiError::coded("gui.agent.load_failed", "gui.agent.loadFailed", error))?
        .into_iter()
        .map(|agent| AgentStatus {
            id: agent.id,
            name: agent.name,
            status: agent.status,
            current_task: None,
            progress: None,
            started_at: None,
            role: None,
            output: None,
            error: None,
            unread_count: 0,
            pending_messages: 0,
            backgrounded: false,
            session_id: None,
        })
        .collect())
}

/// Phase 5: 获取当前活跃的 Agent 列表
#[tauri::command]
pub async fn get_active_agents(state: State<'_, GuiState>) -> Result<Vec<AgentStatus>, GuiError> {
    let bridge_statuses = state.agent_bridge.statuses(false).await;
    Ok(bridge_statuses
        .into_iter()
        .map(from_bridge_status)
        .filter(|status| {
            matches!(
                status.status.as_str(),
                "pending" | "running" | "working" | "waiting_for_message" | "waiting"
            )
        })
        .collect())
}

/// 获取指定 GUI 会话里仍活跃的子 Agent。
#[tauri::command]
pub async fn get_active_child_agents_for_session(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<AgentStatus>, GuiError> {
    let statuses = state
        .agent_bridge
        .statuses(false)
        .await
        .into_iter()
        .map(from_bridge_status)
        .filter(|status| is_active_child_agent_for_session(status, &session_id))
        .collect();

    Ok(statuses)
}

/// 获取指定主会话的全部子 Agent（包括已完成、失败和停止的 Agent）。
///
/// 子 Agent 是主会话工作树的二级节点，不应被建模为独立聊天。调用方可使用
/// `get_subagent_transcript` 读取每个节点的私有 transcript。
#[tauri::command]
pub async fn list_child_agents_for_session(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<AgentStatus>, GuiError> {
    let statuses = state
        .agent_bridge
        .statuses(true)
        .await
        .into_iter()
        .map(from_bridge_status)
        .filter(|status| is_child_agent_for_session(status, &session_id))
        .collect();

    Ok(statuses)
}

/// 获取子 Agent 最近的实时事件。事件同时通过 Tauri event 推送；该命令用于
/// 工作区稍晚挂载时补回已经发生的 thinking/tool 过程。
#[tauri::command]
pub fn get_subagent_live_events(
    agent_id: String,
    parent_session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<serde_json::Value>, GuiError> {
    state
        .agent_bridge
        .live_events(&agent_id, parent_session_id.as_deref())
        .map_err(|error| GuiError::coded("gui.agent.not_found", "gui.agent.notFound", error))
}

/// Phase 5: 获取所有 Agent 状态（含活跃和非活跃）
#[tauri::command]
pub async fn get_all_agent_status(
    state: State<'_, GuiState>,
) -> Result<Vec<AgentStatus>, GuiError> {
    let bridge_statuses = state.agent_bridge.statuses(true).await;
    Ok(bridge_statuses
        .into_iter()
        .map(from_bridge_status)
        .collect())
}

#[tauri::command]
pub async fn get_agent_detail(
    agent_id: String,
    parent_session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<AgentDetail, GuiError> {
    let statuses = get_all_agent_status(state.clone()).await?;
    let mut matches = statuses.into_iter().filter(|status| {
        (status.id == agent_id || status.name == agent_id)
            && parent_session_id
                .as_ref()
                .is_none_or(|parent| status.session_id.as_ref() == Some(parent))
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err(GuiError::coded(
            "gui.agent.not_found",
            "gui.agent.notFound",
            "ambiguous agent; parentSessionId is required",
        ));
    }
    let status = first.ok_or_else(|| {
        GuiError::coded(
            "gui.agent.not_found",
            "gui.agent.notFound",
            format!("agent does not exist or has no status: {agent_id}"),
        )
        .param("agentId", &agent_id)
    })?;
    let related_tasks =
        crate::commands::task::list_tasks_for_session(&state, status.session_id.as_deref())
            .map_err(|error| {
                GuiError::coded(
                    "gui.agent.load_failed",
                    "gui.agent.loadFailed",
                    error.detail.to_string(),
                )
            })?
            .into_iter()
            .filter(|task| {
                task.assigned_agent == status.id
                    || task.assigned_agent == status.name
                    || status
                        .current_task
                        .as_ref()
                        .map(|current| {
                            task.title.contains(current)
                                || task.description.contains(current)
                                || current.contains(&task.title)
                        })
                        .unwrap_or(false)
            })
            .collect();
    Ok(AgentDetail {
        status,
        related_tasks,
    })
}

/// Phase 5: Agent 快照统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSnapshot {
    pub total_workers: u32,
    pub active_workers: u32,
    pub completed_tasks: u32,
    pub failed_tasks: u32,
}

#[tauri::command]
pub async fn get_agent_snapshot(state: State<'_, GuiState>) -> Result<AgentSnapshot, GuiError> {
    let snapshot = state.agent_bridge.snapshot().await;
    Ok(AgentSnapshot {
        total_workers: snapshot.total_workers,
        active_workers: snapshot.active_workers,
        completed_tasks: snapshot.completed_tasks,
        failed_tasks: snapshot.failed_tasks,
    })
}

#[tauri::command]
pub async fn launch_agent_worker(
    request: crate::agent_bridge::LaunchAgentRequest,
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<crate::agent_bridge::LaunchAgentResponse, GuiError> {
    let config = crate::commands::config::try_effective_config_for_session(
        request.session_id.as_deref(),
        &state,
    )
    .map_err(|error| GuiError::coded("gui.agent.launch_failed", "gui.agent.launchFailed", error))?;
    state
        .agent_bridge
        .launch_worker(request, config, app_handle)
        .await
        .map_err(|error| {
            GuiError::coded("gui.agent.launch_failed", "gui.agent.launchFailed", error)
        })
}

#[tauri::command]
pub fn interrupt_agent_worker(
    worker_id: String,
    parent_session_id: String,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    state
        .agent_bridge
        .interrupt_worker_for_session(&worker_id, &parent_session_id)
        .map_err(|error| {
            GuiError::coded(
                "gui.agent.worker_operation_failed",
                "gui.agent.workerOperationFailed",
                error,
            )
        })
}

#[tauri::command]
pub fn resume_agent_worker(
    worker_id: String,
    parent_session_id: String,
    state: State<'_, GuiState>,
    app: AppHandle,
) -> Result<(), GuiError> {
    let config =
        crate::commands::config::try_effective_config_for_session(Some(&parent_session_id), &state)
            .map_err(|error| {
                GuiError::coded(
                    "gui.agent.worker_operation_failed",
                    "gui.agent.workerOperationFailed",
                    error,
                )
            })?;
    state
        .agent_bridge
        .resume_worker_for_session(&worker_id, &parent_session_id, config, app)
        .map_err(|error| {
            GuiError::coded(
                "gui.agent.worker_operation_failed",
                "gui.agent.workerOperationFailed",
                error,
            )
        })
}

#[tauri::command]
pub fn continue_agent_worker(
    worker_id: String,
    message: String,
    parent_session_id: Option<String>,
    api_model: Option<String>,
    api_profile_id: Option<String>,
    state: State<'_, GuiState>,
    app: AppHandle,
) -> Result<(), GuiError> {
    let config = crate::commands::config::try_effective_config_for_session(
        parent_session_id.as_deref(),
        &state,
    );
    state
        .agent_bridge
        .continue_worker_for_session_with_relaunch(
            worker_id,
            message,
            parent_session_id.as_deref(),
            config,
            app,
            api_model,
            api_profile_id,
        )
        .map_err(|error| {
            GuiError::coded(
                "gui.agent.worker_operation_failed",
                "gui.agent.workerOperationFailed",
                error,
            )
        })
}

#[tauri::command]
pub async fn stop_agent_worker(
    worker_id: String,
    parent_session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    state
        .agent_bridge
        .stop_worker_for_session(worker_id, parent_session_id.as_deref())
        .await
        .map_err(|error| {
            GuiError::coded(
                "gui.agent.worker_operation_failed",
                "gui.agent.workerOperationFailed",
                error,
            )
        })
}

fn is_active_child_agent_for_session(status: &AgentStatus, session_id: &str) -> bool {
    let is_active = matches!(
        status.status.as_str(),
        "pending" | "running" | "working" | "waiting" | "waiting_for_message"
    );
    is_active && is_child_agent_for_session(status, session_id)
}

fn is_child_agent_for_session(status: &AgentStatus, session_id: &str) -> bool {
    !matches!(status.role.as_deref(), Some("coordinator"))
        && status.session_id.as_deref() == Some(session_id)
}

#[cfg(test)]
mod tests {
    use super::{AgentStatus, is_active_child_agent_for_session, is_child_agent_for_session};

    fn status(id: &str, state: &str, role: Option<&str>, session_id: Option<&str>) -> AgentStatus {
        AgentStatus {
            id: id.to_string(),
            name: id.to_string(),
            status: state.to_string(),
            current_task: None,
            progress: None,
            started_at: None,
            role: role.map(str::to_string),
            output: None,
            error: None,
            unread_count: 0,
            pending_messages: 0,
            backgrounded: false,
            session_id: session_id.map(str::to_string),
        }
    }

    #[test]
    fn child_agent_filter_preserves_terminal_children_under_their_parent_session() {
        let running_child = status(
            "worker-running",
            "running",
            Some("worker"),
            Some("parent-a"),
        );
        let completed_child = status(
            "worker-completed",
            "completed",
            Some("worker"),
            Some("parent-a"),
        );
        let coordinator = status(
            "coordinator",
            "running",
            Some("coordinator"),
            Some("parent-a"),
        );
        let other_session_child =
            status("worker-other", "running", Some("worker"), Some("parent-b"));

        assert!(is_child_agent_for_session(&running_child, "parent-a"));
        assert!(is_child_agent_for_session(&completed_child, "parent-a"));
        assert!(!is_child_agent_for_session(&coordinator, "parent-a"));
        assert!(!is_child_agent_for_session(
            &other_session_child,
            "parent-a"
        ));

        assert!(is_active_child_agent_for_session(
            &running_child,
            "parent-a"
        ));
        assert!(!is_active_child_agent_for_session(
            &completed_child,
            "parent-a"
        ));
    }
}
