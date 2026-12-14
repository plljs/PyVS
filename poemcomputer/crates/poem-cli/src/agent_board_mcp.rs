//! Caller-bound MCP adapter for Poem's existing durable Agent channels.
//! Stdio is a local host transport, not a remote authentication boundary.

use crate::CliContext;
use crate::session_agent_state::{AgentToolScope, SessionAgentHandles, agent_channel_tools};
use poem_mcp::{McpJsonRpcId, StdioServerConfig, StdioToolService};
use poem_protocol::{PermissionBehavior, PermissionRequest, SessionId, ToolUse, ToolUseId};
use poem_tools::ToolRegistry;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// One host-selected conversation/caller per MCP connection. Embedded hosts
/// must pass the child's inherited CliContext, including its capability policy;
/// no request argument or metadata can change the caller or workspace.
pub struct AgentBoardMcpServer {
    context: CliContext,
    session: SessionId,
    handles: SessionAgentHandles,
    registry: ToolRegistry,
    invocation_scope: String,
    reload_permissions: bool,
}

fn validate_session(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(
            "Agent board session must contain 1..128 ASCII letters, digits, hyphens or underscores"
                .into(),
        );
    }
    Ok(())
}

fn workspace_config(workspace: &Path) -> Result<poem_config::ResolvedConfig, String> {
    let env = std::env::vars().collect();
    poem_config::load_runtime_config(
        workspace,
        None,
        poem_config::EnvConfig::from_map(&env),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| error.to_string())
}

impl AgentBoardMcpServer {
    pub fn new(context: CliContext, session: SessionId) -> Result<Self, String> {
        validate_session(session.as_str())?;
        if let Some(parent) = context.config.get("agentTranscriptParentSessionId") {
            validate_session(parent)?;
        }
        // A worker name alone is not inherited authority. The normal runtime
        // captures this policy when constructing a real child context.
        if context.agent_worker_name.is_some() && context.capability_policy.is_none() {
            return Err("Child Agent board requires its inherited capability policy".into());
        }
        let scope = AgentToolScope::for_context(&context).ok_or("Invalid bound Agent identity")?;
        let handles = crate::runtime::runtime_agent_session_handles(&context, &session)
            .map_err(|error| error.to_string())?;
        let mut registry = ToolRegistry::new();
        for tool in agent_channel_tools(handles.clone(), scope) {
            registry.register(tool);
        }
        if let Some(policy) = &context.capability_policy {
            registry
                .retain_tools_by_policy(policy.allowed_tools.as_deref(), &policy.disallowed_tools);
        }
        let service = Self {
            context,
            session: handles.session_id.clone(),
            handles,
            registry,
            invocation_scope: uuid::Uuid::new_v4().to_string(),
            reload_permissions: false,
        };
        service.check_caller()?;
        Ok(service)
    }

    /// The executable binds the main conversation only. Child hosts use new()
    /// with the inherited context; a CLI flag cannot impersonate a child.
    pub fn from_workspace(workspace: &Path, session: SessionId) -> Result<Self, String> {
        let context = CliContext::from_runtime_config(workspace_config(workspace)?)
            .with_workspace_root(workspace);
        let mut service = Self::new(context, session)?;
        service.reload_permissions = true;
        Ok(service)
    }

    fn check_caller(&self) -> Result<(), String> {
        if !self.handles.is_current() {
            return Err("Agent board session was retired".into());
        }
        if let Some(caller) = self.context.agent_worker_name.as_deref() {
            let snapshot = self
                .handles
                .supervisor
                .snapshot()
                .map_err(|error| error.to_string())?;
            if !snapshot
                .runs
                .iter()
                .any(|run| run.spec.id.as_str() == caller && !run.is_terminal())
            {
                return Err("Agent board caller is not active in the bound conversation".into());
            }
        }
        Ok(())
    }

    fn call_id(&self, id: &McpJsonRpcId) -> ToolUseId {
        // Preserve the numeric/string distinction without putting untrusted
        // request IDs into filenames or making cross-connection retry promises.
        let mut hash = Sha256::new();
        hash.update(b"poem.agent-board-mcp.v1\0");
        hash.update(self.invocation_scope.as_bytes());
        hash.update(serde_json::to_vec(id).expect("JSON-RPC ID serialization"));
        ToolUseId::new(format!("agent-board-mcp:{:x}", hash.finalize())).expect("nonempty digest")
    }

    fn execute(&self, call: &ToolUse) -> Result<Value, String> {
        self.check_caller()?;
        let mut context = self.context.clone();
        if self.reload_permissions {
            context.runtime_config = workspace_config(&context.workspace_root)?;
        }
        let writing = self.registry.requires_permission(call);
        if writing && !context.allow_write {
            return Err("Agent board writes are disabled by the host".into());
        }
        let fallback = if writing {
            PermissionBehavior::Ask
        } else {
            PermissionBehavior::Allow
        };
        let request = PermissionRequest::new(
            self.session.clone(),
            call.id.clone(),
            call.name.clone(),
            "Agent board MCP tool request",
        )
        .with_tool_input_json(call.input_json.clone());
        let permission = crate::runtime::native_noninteractive_permission_resolver(&context)
            .resolve(&request, &fallback);
        if permission.behavior != PermissionBehavior::Allow || permission.tool_use_id != call.id {
            return Err("Agent board tool is not authorized; configure permission rules or use the host approval flow".into());
        }
        // Permission UI may have blocked while the conversation was retired.
        self.check_caller()?;
        let execution = self
            .registry
            .execute_with_permission_grant(call)
            .map_err(|error| error.to_string())?;
        let mut result = json!({"content":[{"type":"text","text":execution.result.content}],"isError":execution.result.is_error});
        if let Ok(content) = serde_json::from_str::<Value>(&execution.result.content) {
            if content.is_object() {
                result["structuredContent"] = content;
            }
        }
        Ok(result)
    }
}

impl StdioToolService for AgentBoardMcpServer {
    fn list_tools(&self) -> Vec<Value> {
        if self.check_caller().is_err() {
            return Vec::new();
        }
        self.registry.tool_names().into_iter().filter_map(|name| self.registry.find(name)).map(|tool| {
            // These eight tools have static read/write semantics; annotations
            // are hints only. Permission checks still run on every call.
            let probe = ToolUse::new(ToolUseId::new("annotation").unwrap(), tool.name(), "{}").unwrap();
            json!({"name":tool.name(),"description":tool.description(),"inputSchema":tool.input_schema(),
                "annotations":{"readOnlyHint":tool.is_read_only(&probe),"destructiveHint":false,"openWorldHint":false}})
        }).collect()
    }

    fn call_tool(&self, id: &McpJsonRpcId, name: &str, arguments: Value) -> Result<Value, String> {
        let tool = self.registry.find(name).ok_or("Unknown Agent board tool")?;
        if !arguments.is_object() {
            return Err("Agent board arguments must be an object".into());
        }
        poem_mcp::validate_json_schema_instance(&arguments, &tool.input_schema())
            .map_err(|_| "Agent board arguments do not match the tool schema".to_string())?;
        let call = ToolUse::new(self.call_id(id), name, arguments.to_string())
            .map_err(|error| error.to_string())?;
        Ok(self.execute(&call).unwrap_or_else(
            |error| json!({"content":[{"type":"text","text":error}],"isError":true}),
        ))
    }
}

/// Parse only host launch arguments. Plain --mcp-server retains its old empty
/// catalog; the additional session option opts into real durable board tools.
pub(crate) fn board_session_argument(arguments: &[String]) -> Result<Option<SessionId>, String> {
    match arguments {
        [] => Ok(None),
        [flag, id] if flag == "--agent-board-session" => {
            validate_session(id)?;
            Ok(Some(
                SessionId::new(id.clone()).map_err(|error| error.to_string())?,
            ))
        }
        _ => Err("Usage: poem --mcp-server [--agent-board-session SESSION_ID]".into()),
    }
}

pub(crate) fn run_from_stdio(arguments: &[String]) -> Result<(), String> {
    match board_session_argument(arguments)? {
        None => poem_mcp::run_stdio_server(crate::mcp::snapshot_registry())
            .map_err(|error| error.to_string()),
        Some(session) => {
            let workspace = std::env::current_dir().map_err(|error| error.to_string())?;
            let service = AgentBoardMcpServer::from_workspace(&workspace, session)?;
            poem_mcp::run_stdio_server_with_service(
                &service,
                StdioServerConfig {
                    server_name: "Poem Agent Board".into(),
                    ..Default::default()
                },
            )
            .map_err(|error| error.to_string())
        }
    }
}
