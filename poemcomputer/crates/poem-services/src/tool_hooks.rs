//! 工具钩子服务。
//!
//! 本模块对齐 TS `services/tools/toolHooks.ts`，提供工具钩子功能。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::permission_engine::{DecisionReason, PermissionDecision, PermissionEngine};

/// 钩子类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookType {
    /// 工具执行前。
    PreToolUse,
    /// 工具执行后。
    PostToolUse,
    /// 工具执行失败后。
    PostToolUseFailure,
    /// 自定义。
    Custom(String),
}

/// 钩子条件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HookCondition {
    /// 匹配特定工具。
    ToolName(String),
    /// 匹配工具名称模式（前缀）。
    ToolPrefix(String),
    /// 匹配输入包含特定字段。
    InputContains(String),
    /// 无条件。
    Always,
    /// 自定义条件。
    Custom(String),
}

/// 已注册的钩子。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredHook {
    /// 钩子 ID。
    pub id: String,
    /// 钩子类型。
    pub hook_type: HookType,
    /// 条件。
    pub condition: HookCondition,
    /// 优先级（越高越先执行）。
    pub priority: i32,
    /// 是否启用。
    pub enabled: bool,
    /// 描述。
    pub description: String,
}

/// 钩子权限行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HookPermissionBehavior {
    /// 允许工具继续执行。
    Allow,
    /// 拒绝工具执行。
    Deny,
    /// 进入正常询问流程。
    Ask,
    /// 不改变权限流程，仅透传其它输出。
    Passthrough,
}

/// 钩子阻断错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookBlockingError {
    /// 阻断原因。
    pub blocking_error: String,
    /// 产生阻断的命令或来源。
    pub command: String,
}

/// PermissionRequest hook 的决策输出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionRequestResult {
    /// 允许权限请求，可携带改写后的输入和权限更新。
    Allow {
        #[serde(rename = "updatedInput", skip_serializing_if = "Option::is_none")]
        updated_input: Option<Value>,
        #[serde(
            rename = "updatedPermissions",
            default,
            skip_serializing_if = "Vec::is_empty"
        )]
        updated_permissions: Vec<Value>,
    },
    /// 拒绝权限请求。
    Deny {
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        interrupt: Option<bool>,
    },
}

/// Elicitation / ElicitationResult hook 的响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationResponse {
    /// `accept` / `decline` / `cancel`。
    pub action: String,
    /// MCP elicitation content。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
}

/// Elicitation hook 对主流程的决策。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ElicitationHookDecision {
    /// hook 未提供响应，继续展示 UI 或保留原始结果。
    Continue,
    /// hook 直接提供响应，调用方可跳过 UI 或覆写结果。
    Respond(ElicitationResponse),
    /// hook 阻塞请求，调用方应按 TS 语义返回 decline。
    Decline {
        /// 阻塞原因。
        reason: String,
    },
}

/// 钩子事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEvent {
    /// 钩子类型。
    pub hook_type: HookType,
    /// 工具名称。
    pub tool_name: String,
    /// 输入 JSON。
    pub input_json: String,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 触发的钩子 ID。
    pub hook_id: Option<String>,
}

/// 钩子结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookResult {
    /// 是否允许继续。
    pub allow: bool,
    /// 消息。
    pub message: Option<String>,
    /// 修改后的输入 JSON 字符串（兼容旧 Rust 调用方）。
    pub modified_input: Option<String>,
    /// TS hookSpecificOutput.updatedInput 的结构化值。
    pub updated_input: Option<Value>,
    /// 是否停止后续钩子。
    pub stop_propagation: bool,
    /// 阻断错误。
    pub blocking_error: Option<HookBlockingError>,
    /// 是否阻止主流程继续。
    pub prevent_continuation: bool,
    /// 停止原因。
    pub stop_reason: Option<String>,
    /// 权限行为。
    pub permission_behavior: Option<HookPermissionBehavior>,
    /// 权限决策原因。
    pub permission_decision_reason: Option<String>,
    /// 附加上下文。
    pub additional_contexts: Vec<String>,
    /// MCP 工具输出更新。
    pub updated_mcp_tool_output: Option<Value>,
    /// PermissionRequest hook 结果。
    pub permission_request_result: Option<PermissionRequestResult>,
    /// Elicitation hook 响应。
    pub elicitation_response: Option<ElicitationResponse>,
    /// ElicitationResult hook 响应。
    pub elicitation_result_response: Option<ElicitationResponse>,
    /// PermissionDenied hook 的重试标记。
    pub retry: Option<bool>,
    /// SessionStart hook 注入的初始用户消息。
    pub initial_user_message: Option<String>,
    /// SessionStart / CwdChanged / FileChanged hook 返回的 watchPaths。
    pub watch_paths: Vec<String>,
    /// WorktreeCreate hook 返回的 worktreePath。
    pub worktree_path: Option<String>,
    /// suppressOutput 标记。
    pub suppress_output: bool,
    /// 匹配到的钩子数量。
    pub matched_hooks: usize,
    /// 是否仅完成匹配审计而未运行真实外部钩子。
    pub runtime_unavailable: bool,
}

/// PreToolUse hook 权限决策解析结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedHookPermission {
    /// 最终权限决策。
    pub decision: PermissionDecision,
    /// 权限流程和工具执行应使用的输入 JSON。
    pub input_json: String,
}

/// PermissionRequest hook 应用后的决策。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedPermissionRequestHook {
    /// 最终权限决策。
    pub decision: PermissionDecision,
    /// 权限流程和工具执行应使用的输入 JSON。
    pub input_json: String,
    /// 应用的权限更新数量。
    pub applied_permission_updates: usize,
}

impl HookResult {
    /// 创建默认允许结果。
    fn allow() -> Self {
        Self {
            allow: true,
            message: None,
            modified_input: None,
            updated_input: None,
            stop_propagation: false,
            blocking_error: None,
            prevent_continuation: false,
            stop_reason: None,
            permission_behavior: None,
            permission_decision_reason: None,
            additional_contexts: Vec::new(),
            updated_mcp_tool_output: None,
            permission_request_result: None,
            elicitation_response: None,
            elicitation_result_response: None,
            retry: None,
            initial_user_message: None,
            watch_paths: Vec::new(),
            worktree_path: None,
            suppress_output: false,
            matched_hooks: 0,
            runtime_unavailable: false,
        }
    }

    fn permission_precedence(behavior: &HookPermissionBehavior) -> u8 {
        match behavior {
            HookPermissionBehavior::Deny => 3,
            HookPermissionBehavior::Ask => 2,
            HookPermissionBehavior::Allow => 1,
            HookPermissionBehavior::Passthrough => 0,
        }
    }
}

/// 钩子配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最大钩子数。
    pub max_hooks: usize,
    /// 是否启用链式执行。
    pub chain_execution: bool,
}

impl Default for HookConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_hooks: 10,
            chain_execution: true,
        }
    }
}

/// 工具钩子服务。
#[derive(Debug)]
pub struct ToolHookService {
    /// 配置。
    config: HookConfig,
    /// 已注册的钩子。
    hooks: Vec<RegisteredHook>,
    /// 钩子历史。
    history: Vec<HookEvent>,
}

impl ToolHookService {
    /// 创建工具钩子服务。
    pub fn new(config: HookConfig) -> Self {
        Self {
            config,
            hooks: Vec::new(),
            history: Vec::new(),
        }
    }

    /// 注册钩子。
    pub fn register_hook(&mut self, hook: RegisteredHook) -> bool {
        if self.hooks.len() >= self.config.max_hooks {
            return false;
        }
        if self.hooks.iter().any(|h| h.id == hook.id) {
            return false;
        }
        self.hooks.push(hook);
        // 按优先级排序（高优先级在前）
        self.hooks.sort_by(|a, b| b.priority.cmp(&a.priority));
        true
    }

    /// 注销钩子。
    pub fn unregister_hook(&mut self, id: &str) -> bool {
        let len_before = self.hooks.len();
        self.hooks.retain(|h| h.id != id);
        self.hooks.len() < len_before
    }

    /// 启用/禁用钩子。
    pub fn set_hook_enabled(&mut self, id: &str, enabled: bool) -> bool {
        if let Some(hook) = self.hooks.iter_mut().find(|h| h.id == id) {
            hook.enabled = enabled;
            true
        } else {
            false
        }
    }

    /// 解析 TS hook 同步 JSON 输出。
    ///
    /// 该函数只处理 `types/hooks.ts` 中同步 hook 输出的稳定字段，不执行命令、
    /// callback 或 HTTP hook。异步 hook 输出需要 AsyncHookRegistry 运行时支持，
    /// 当前 Rust 迁移尚未具备，因此返回错误而不是伪装成功。
    pub fn parse_hook_json_output(
        json_output: &str,
        command: &str,
        expected_hook_type: &HookType,
    ) -> Result<HookResult, String> {
        let value: Value = serde_json::from_str(json_output)
            .map_err(|error| format!("invalid hook JSON: {error}"))?;

        if value
            .get("async")
            .and_then(Value::as_bool)
            .is_some_and(|enabled| enabled)
        {
            return Err("async hook output requires hook runtime registry".to_string());
        }

        let mut result = HookResult::allow();

        if value
            .get("continue")
            .and_then(Value::as_bool)
            .is_some_and(|should_continue| !should_continue)
        {
            result.prevent_continuation = true;
            result.stop_propagation = true;
            result.stop_reason = value
                .get("stopReason")
                .and_then(Value::as_str)
                .map(str::to_string);
        }

        if let Some(system_message) = value.get("systemMessage").and_then(Value::as_str) {
            result.message = Some(system_message.to_string());
        }
        if value
            .get("suppressOutput")
            .and_then(Value::as_bool)
            .is_some_and(|suppress| suppress)
        {
            result.suppress_output = true;
        }

        if let Some(decision) = value.get("decision").and_then(Value::as_str) {
            match decision {
                "approve" => {
                    result.permission_behavior = Some(HookPermissionBehavior::Allow);
                }
                "block" => {
                    let reason = value
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("Blocked by hook")
                        .to_string();
                    result.allow = false;
                    result.permission_behavior = Some(HookPermissionBehavior::Deny);
                    result.permission_decision_reason = Some(reason.clone());
                    result.blocking_error = Some(HookBlockingError {
                        blocking_error: reason,
                        command: command.to_string(),
                    });
                }
                _ => return Err(format!("unknown hook decision: {decision}")),
            }
        }

        if let Some(specific) = value.get("hookSpecificOutput") {
            Self::apply_hook_specific_output(&mut result, specific, command, expected_hook_type)?;
        }

        Ok(result)
    }

    /// 将 PreToolUse hook 权限输出解析为最终权限决策。
    ///
    /// 对齐 TS `resolveHookPermissionDecision` 的核心迁移语义：
    /// - hook `allow` 可以跳过普通权限提示，但不能覆盖 settings deny/ask 规则；
    /// - hook `allow` / `ask` 携带的 `updatedInput` 会成为后续权限检查输入；
    /// - hook `deny` 直接拒绝，且忽略 `updatedInput`；
    /// - 无 hook 决策时走正常权限流程，passthrough `updatedInput` 同样参与检查。
    pub fn resolve_pre_tool_permission(
        hook_result: Option<&HookResult>,
        tool_name: &str,
        input_json: &str,
        permission_engine: &mut PermissionEngine,
    ) -> Result<ResolvedHookPermission, String> {
        let behavior = hook_result.and_then(|result| result.permission_behavior.as_ref());
        let updated_input = hook_result.and_then(|result| result.updated_input.as_ref());

        match behavior {
            Some(HookPermissionBehavior::Allow) => {
                let hook_input = Self::resolved_input_json(updated_input, input_json)?;
                let permission_input = Self::permission_input_for_tool(tool_name, &hook_input);
                if let Some(rule_decision) =
                    permission_engine.check_rule_based_objection(tool_name, &permission_input)
                {
                    return Ok(ResolvedHookPermission {
                        decision: rule_decision,
                        input_json: hook_input,
                    });
                }

                Ok(ResolvedHookPermission {
                    decision: PermissionDecision::Allow {
                        reason: Some(DecisionReason::Hook {
                            hook_name: format!("PreToolUse:{tool_name}"),
                            reason: hook_result
                                .and_then(|result| result.permission_decision_reason.clone()),
                        }),
                        user_modified: false,
                    },
                    input_json: hook_input,
                })
            }
            Some(HookPermissionBehavior::Deny) => {
                let message = hook_result
                    .and_then(|result| result.permission_decision_reason.clone())
                    .or_else(|| {
                        hook_result.and_then(|result| {
                            result
                                .blocking_error
                                .as_ref()
                                .map(|error| error.blocking_error.clone())
                        })
                    })
                    .unwrap_or_else(|| format!("Hook PreToolUse:{tool_name} denied this tool"));
                Ok(ResolvedHookPermission {
                    decision: PermissionDecision::Deny {
                        message: message.clone(),
                        reason: DecisionReason::Hook {
                            hook_name: format!("PreToolUse:{tool_name}"),
                            reason: Some(message),
                        },
                    },
                    input_json: input_json.to_string(),
                })
            }
            Some(HookPermissionBehavior::Ask) => {
                let ask_input = Self::resolved_input_json(updated_input, input_json)?;
                Ok(ResolvedHookPermission {
                    decision: PermissionDecision::Ask {
                        message: hook_result
                            .and_then(|result| result.permission_decision_reason.clone())
                            .unwrap_or_else(|| {
                                format!(
                                    "Hook PreToolUse:{tool_name} requires approval for this tool"
                                )
                            }),
                        reason: Some(DecisionReason::Hook {
                            hook_name: format!("PreToolUse:{tool_name}"),
                            reason: hook_result
                                .and_then(|result| result.permission_decision_reason.clone()),
                        }),
                        suggestions: Vec::new(),
                    },
                    input_json: ask_input,
                })
            }
            Some(HookPermissionBehavior::Passthrough) | None => {
                let next_input = Self::resolved_input_json(updated_input, input_json)?;
                let permission_input = Self::permission_input_for_tool(tool_name, &next_input);
                let decision = permission_engine.check_permission(tool_name, &permission_input);
                Ok(ResolvedHookPermission {
                    decision,
                    input_json: next_input,
                })
            }
        }
    }

    /// 应用 PermissionRequest hook 的业务结果。
    ///
    /// 该入口对齐 TS `PermissionRequest` hook 后续链路的纯业务部分：
    /// allow 可改写输入并携带 `updatedPermissions`；deny 直接拒绝。这里不弹 UI、
    /// 不写 settings 文件、不运行外部 hook，只把更新应用到给定 PermissionEngine
    /// 的内存上下文，供调用方继续执行工具或持久化配置。
    pub fn apply_permission_request_result(
        hook_result: &HookResult,
        tool_name: &str,
        input_json: &str,
        permission_engine: &mut PermissionEngine,
    ) -> Result<AppliedPermissionRequestHook, String> {
        match hook_result.permission_request_result.as_ref() {
            Some(PermissionRequestResult::Allow {
                updated_input,
                updated_permissions,
            }) => {
                let next_input = Self::resolved_input_json(updated_input.as_ref(), input_json)?;
                let applied_permission_updates =
                    permission_engine.apply_permission_update_values(updated_permissions)?;
                Ok(AppliedPermissionRequestHook {
                    decision: PermissionDecision::Allow {
                        reason: Some(DecisionReason::Hook {
                            hook_name: format!("PermissionRequest:{tool_name}"),
                            reason: hook_result.permission_decision_reason.clone(),
                        }),
                        user_modified: updated_input.is_some(),
                    },
                    input_json: next_input,
                    applied_permission_updates,
                })
            }
            Some(PermissionRequestResult::Deny { message, .. }) => {
                let message = message
                    .clone()
                    .or_else(|| hook_result.permission_decision_reason.clone())
                    .unwrap_or_else(|| {
                        format!("Hook PermissionRequest:{tool_name} denied this tool")
                    });
                Ok(AppliedPermissionRequestHook {
                    decision: PermissionDecision::Deny {
                        message: message.clone(),
                        reason: DecisionReason::Hook {
                            hook_name: format!("PermissionRequest:{tool_name}"),
                            reason: Some(message),
                        },
                    },
                    input_json: input_json.to_string(),
                    applied_permission_updates: 0,
                })
            }
            None => Err("hook result does not contain PermissionRequest output".to_string()),
        }
    }

    /// 将 Elicitation hook 输出转换为调用方可消费的业务决策。
    pub fn resolve_elicitation_hook(result: &HookResult) -> ElicitationHookDecision {
        Self::resolve_elicitation_response(
            result.elicitation_response.as_ref(),
            result
                .blocking_error
                .as_ref()
                .map(|error| error.blocking_error.as_str())
                .unwrap_or("Elicitation denied by hook"),
        )
    }

    /// 将 ElicitationResult hook 输出转换为调用方可消费的业务决策。
    pub fn resolve_elicitation_result_hook(result: &HookResult) -> ElicitationHookDecision {
        Self::resolve_elicitation_response(
            result.elicitation_result_response.as_ref(),
            result
                .blocking_error
                .as_ref()
                .map(|error| error.blocking_error.as_str())
                .unwrap_or("Elicitation result blocked by hook"),
        )
    }

    /// 合并一批真实 hook 运行结果。
    ///
    /// 对齐 TS `utils/hooks.ts::executeHooks` 与
    /// `services/tools/toolHooks.ts::runPreToolUseHooks` 的服务层语义：
    /// - 权限决策按 `deny > ask > allow` 汇总，`passthrough` 不改变决策；
    /// - 同优先级的后续决策覆盖原因与阻断信息；
    /// - `additionalContext` 全量累积，`updatedMCPToolOutput` 以后出现者覆盖；
    /// - `updatedInput` 可由 allow/ask 或无权限决策的 passthrough hook 传播；
    /// - deny 决策本身不传播自己的 `updatedInput`，因为工具不会执行。
    pub fn merge_hook_results<I>(results: I) -> Result<HookResult, String>
    where
        I: IntoIterator<Item = HookResult>,
    {
        let mut merged = HookResult::allow();
        let mut selected_precedence = 0;
        let mut saw_result = false;

        for mut result in results {
            saw_result = true;
            merged.matched_hooks += result.matched_hooks;
            merged.runtime_unavailable |= result.runtime_unavailable;

            if !result.allow {
                merged.allow = false;
            }
            if result.stop_propagation {
                merged.stop_propagation = true;
            }
            if result.prevent_continuation {
                merged.prevent_continuation = true;
            }
            if result.stop_reason.is_some() {
                merged.stop_reason = result.stop_reason.take();
            }
            if result.message.is_some() {
                merged.message = result.message.take();
            }

            merged
                .additional_contexts
                .append(&mut result.additional_contexts);

            if result.updated_mcp_tool_output.is_some() {
                merged.updated_mcp_tool_output = result.updated_mcp_tool_output.take();
            }
            if result.permission_request_result.is_some() {
                merged.permission_request_result = result.permission_request_result.take();
            }
            if result.elicitation_response.is_some() {
                merged.elicitation_response = result.elicitation_response.take();
            }
            if result.elicitation_result_response.is_some() {
                merged.elicitation_result_response = result.elicitation_result_response.take();
            }
            if result.retry.is_some() {
                merged.retry = result.retry;
            }
            if result.initial_user_message.is_some() {
                merged.initial_user_message = result.initial_user_message.take();
            }
            if result.worktree_path.is_some() {
                merged.worktree_path = result.worktree_path.take();
            }
            if result.suppress_output {
                merged.suppress_output = true;
            }
            merged.watch_paths.append(&mut result.watch_paths);

            let result_behavior = result.permission_behavior.take();
            let result_precedence = result_behavior
                .as_ref()
                .map(HookResult::permission_precedence)
                .unwrap_or(0);
            if result_precedence > 0 && result_precedence >= selected_precedence {
                selected_precedence = result_precedence;
                merged.permission_behavior = result_behavior.clone();
                merged.permission_decision_reason = result.permission_decision_reason.take();
                if result_precedence
                    == HookResult::permission_precedence(&HookPermissionBehavior::Deny)
                {
                    merged.allow = false;
                    merged.blocking_error = result.blocking_error.take();
                }
            }

            let can_propagate_updated_input = matches!(
                result_behavior.as_ref(),
                Some(HookPermissionBehavior::Allow | HookPermissionBehavior::Ask) | None
            );
            if can_propagate_updated_input && let Some(updated_input) = result.updated_input.take()
            {
                if !updated_input.is_object() {
                    return Err("hook updatedInput must be a JSON object".to_string());
                }
                merged.modified_input =
                    Some(serde_json::to_string(&updated_input).map_err(|error| {
                        format!("failed to serialize hook updatedInput: {error}")
                    })?);
                merged.updated_input = Some(updated_input);
            }
        }

        if !saw_result {
            return Ok(merged);
        }

        Ok(merged)
    }

    fn resolved_input_json(
        updated_input: Option<&Value>,
        original_input: &str,
    ) -> Result<String, String> {
        let Some(updated_input) = updated_input else {
            return Ok(original_input.to_string());
        };
        if !updated_input.is_object() {
            return Err("hook updatedInput must be a JSON object".to_string());
        }
        serde_json::to_string(updated_input)
            .map_err(|error| format!("failed to serialize hook updatedInput: {error}"))
    }

    fn permission_input_for_tool(tool_name: &str, input_json: &str) -> String {
        if !matches!(tool_name, "Bash" | "PowerShell") {
            return input_json.to_string();
        }

        serde_json::from_str::<Value>(input_json)
            .ok()
            .and_then(|value| {
                value
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| input_json.to_string())
    }

    fn resolve_elicitation_response(
        response: Option<&ElicitationResponse>,
        decline_reason: &str,
    ) -> ElicitationHookDecision {
        match response {
            Some(response) if response.action == "decline" => ElicitationHookDecision::Decline {
                reason: decline_reason.to_string(),
            },
            Some(response) => ElicitationHookDecision::Respond(response.clone()),
            None => ElicitationHookDecision::Continue,
        }
    }

    /// 应用 hookSpecificOutput 字段。
    fn apply_hook_specific_output(
        result: &mut HookResult,
        specific: &Value,
        command: &str,
        expected_hook_type: &HookType,
    ) -> Result<(), String> {
        let Some(event_name) = specific.get("hookEventName").and_then(Value::as_str) else {
            return Err("hookSpecificOutput.hookEventName is required".to_string());
        };

        if !Self::hook_type_matches_event_name(expected_hook_type, event_name) {
            return Err(format!(
                "hookSpecificOutput event {event_name} does not match expected hook type"
            ));
        }

        if let Some(additional_context) = specific.get("additionalContext").and_then(Value::as_str)
        {
            result
                .additional_contexts
                .push(additional_context.to_string());
        }

        match event_name {
            "PreToolUse" => {
                if let Some(permission) = specific.get("permissionDecision").and_then(Value::as_str)
                {
                    result.permission_behavior = Some(Self::parse_permission_behavior(permission)?);
                    if result.permission_behavior == Some(HookPermissionBehavior::Deny) {
                        let reason = specific
                            .get("permissionDecisionReason")
                            .and_then(Value::as_str)
                            .unwrap_or("Blocked by hook")
                            .to_string();
                        result.allow = false;
                        result.blocking_error = Some(HookBlockingError {
                            blocking_error: reason.clone(),
                            command: command.to_string(),
                        });
                        result.permission_decision_reason = Some(reason);
                    }
                }

                if let Some(reason) = specific
                    .get("permissionDecisionReason")
                    .and_then(Value::as_str)
                {
                    result.permission_decision_reason = Some(reason.to_string());
                }

                if let Some(updated_input) = specific.get("updatedInput") {
                    if !updated_input.is_object() {
                        return Err("hook updatedInput must be a JSON object".to_string());
                    }
                    result.updated_input = Some(updated_input.clone());
                    result.modified_input = Some(updated_input.to_string());
                }
            }
            "UserPromptSubmit" | "Setup" | "SubagentStart" | "Notification" => {}
            "SessionStart" => {
                result.initial_user_message = specific
                    .get("initialUserMessage")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                result.watch_paths = Self::parse_watch_paths(specific)?;
            }
            "PostToolUse" => {
                if let Some(updated_output) = specific.get("updatedMCPToolOutput") {
                    result.updated_mcp_tool_output = Some(updated_output.clone());
                }
            }
            "PostToolUseFailure" => {}
            "PermissionDenied" => {
                result.retry = specific.get("retry").and_then(Value::as_bool);
            }
            "PermissionRequest" => {
                if let Some(decision) = specific.get("decision") {
                    let permission_result = Self::parse_permission_request_result(decision)?;
                    match &permission_result {
                        PermissionRequestResult::Allow { updated_input, .. } => {
                            result.permission_behavior = Some(HookPermissionBehavior::Allow);
                            if let Some(updated_input) = updated_input {
                                result.updated_input = Some(updated_input.clone());
                                result.modified_input = Some(updated_input.to_string());
                            }
                        }
                        PermissionRequestResult::Deny { message, .. } => {
                            result.permission_behavior = Some(HookPermissionBehavior::Deny);
                            result.permission_decision_reason = message.clone();
                        }
                    }
                    result.permission_request_result = Some(permission_result);
                }
            }
            "Elicitation" => {
                if let Some(response) = Self::parse_elicitation_response(specific)? {
                    if response.action == "decline" {
                        let reason = result
                            .permission_decision_reason
                            .clone()
                            .unwrap_or_else(|| "Elicitation denied by hook".to_string());
                        result.allow = false;
                        result.blocking_error = Some(HookBlockingError {
                            blocking_error: reason,
                            command: command.to_string(),
                        });
                    }
                    result.elicitation_response = Some(response);
                }
            }
            "ElicitationResult" => {
                if let Some(response) = Self::parse_elicitation_response(specific)? {
                    if response.action == "decline" {
                        let reason = result
                            .permission_decision_reason
                            .clone()
                            .unwrap_or_else(|| "Elicitation result blocked by hook".to_string());
                        result.allow = false;
                        result.blocking_error = Some(HookBlockingError {
                            blocking_error: reason,
                            command: command.to_string(),
                        });
                    }
                    result.elicitation_result_response = Some(response);
                }
            }
            "CwdChanged" | "FileChanged" => {
                result.watch_paths = Self::parse_watch_paths(specific)?;
            }
            "WorktreeCreate" => {
                result.worktree_path = Some(
                    specific
                        .get("worktreePath")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            "hookSpecificOutput.worktreePath is required for WorktreeCreate"
                                .to_string()
                        })?
                        .to_string(),
                );
            }
            _ => {}
        }

        Ok(())
    }

    fn parse_permission_request_result(
        decision: &Value,
    ) -> Result<PermissionRequestResult, String> {
        let behavior = decision
            .get("behavior")
            .and_then(Value::as_str)
            .ok_or_else(|| "PermissionRequest decision.behavior is required".to_string())?;
        match behavior {
            "allow" => {
                let updated_input = decision.get("updatedInput").cloned();
                if let Some(updated_input) = &updated_input
                    && !updated_input.is_object()
                {
                    return Err("hook updatedInput must be a JSON object".to_string());
                }
                let updated_permissions = decision
                    .get("updatedPermissions")
                    .map(|permissions| {
                        permissions.as_array().cloned().ok_or_else(|| {
                            "PermissionRequest updatedPermissions must be an array".to_string()
                        })
                    })
                    .transpose()?
                    .unwrap_or_default();
                Ok(PermissionRequestResult::Allow {
                    updated_input,
                    updated_permissions,
                })
            }
            "deny" => Ok(PermissionRequestResult::Deny {
                message: decision
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                interrupt: decision.get("interrupt").and_then(Value::as_bool),
            }),
            _ => Err(format!(
                "unknown PermissionRequest decision behavior: {behavior}"
            )),
        }
    }

    fn parse_elicitation_response(specific: &Value) -> Result<Option<ElicitationResponse>, String> {
        let Some(action) = specific.get("action").and_then(Value::as_str) else {
            return Ok(None);
        };
        if !matches!(action, "accept" | "decline" | "cancel") {
            return Err(format!("unknown elicitation action: {action}"));
        }
        Ok(Some(ElicitationResponse {
            action: action.to_string(),
            content: specific.get("content").cloned(),
        }))
    }

    fn parse_watch_paths(specific: &Value) -> Result<Vec<String>, String> {
        let Some(watch_paths) = specific.get("watchPaths") else {
            return Ok(Vec::new());
        };
        let Some(watch_paths) = watch_paths.as_array() else {
            return Err("hookSpecificOutput.watchPaths must be an array".to_string());
        };
        watch_paths
            .iter()
            .map(|path| {
                path.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "hookSpecificOutput.watchPaths must contain strings".to_string())
            })
            .collect()
    }

    /// 判断 Rust hook 类型是否匹配 TS hook event 名。
    fn hook_type_matches_event_name(hook_type: &HookType, event_name: &str) -> bool {
        match hook_type {
            HookType::PreToolUse => event_name == "PreToolUse",
            HookType::PostToolUse => event_name == "PostToolUse",
            HookType::PostToolUseFailure => event_name == "PostToolUseFailure",
            HookType::Custom(name) => name == event_name,
        }
    }

    /// 解析 TS permissionDecision 字段。
    fn parse_permission_behavior(value: &str) -> Result<HookPermissionBehavior, String> {
        match value {
            "allow" => Ok(HookPermissionBehavior::Allow),
            "deny" => Ok(HookPermissionBehavior::Deny),
            "ask" => Ok(HookPermissionBehavior::Ask),
            _ => Err(format!("unknown hook permission behavior: {value}")),
        }
    }

    /// 检查钩子条件是否匹配。
    ///
    /// 支持的条件类型：
    /// - ToolName: 精确匹配工具名称
    /// - ToolPrefix: 工具名称前缀匹配
    /// - InputContains: 输入 JSON 的字段名或字符串/数字/布尔值包含指定内容
    /// - Always: 无条件匹配
    /// - Custom: 自定义条件，格式见 `evaluate_custom_condition`
    fn matches_condition(condition: &HookCondition, tool_name: &str, input_json: &str) -> bool {
        let input = serde_json::from_str::<Value>(input_json).ok();
        match condition {
            HookCondition::ToolName(name) => tool_name == name,
            HookCondition::ToolPrefix(prefix) => tool_name.starts_with(prefix),
            HookCondition::InputContains(needle) => input
                .as_ref()
                .is_some_and(|value| Self::json_contains(value, needle)),
            HookCondition::Always => true,
            HookCondition::Custom(expr) => {
                Self::evaluate_custom_condition(expr, tool_name, input.as_ref())
            }
        }
    }

    /// 评估自定义条件表达式。
    ///
    /// 支持的表达式格式：
    /// - `tool_name=value`: 检查工具名称是否等于值
    /// - `tool_prefix=value`: 检查工具名称是否以值开头
    /// - `input_contains=value`: 检查输入 JSON 的字段名或标量值是否包含值
    /// - `field:name=value`: 检查输入 JSON 中字段或点路径字段是否等于值
    /// - `field_contains:name=value`: 检查输入 JSON 中字段或点路径字段是否包含值
    /// - `always`: 无条件匹配
    fn evaluate_custom_condition(expr: &str, tool_name: &str, input: Option<&Value>) -> bool {
        let expr = expr.trim();
        if expr == "always" {
            return true;
        }
        if let Some((key, value)) = expr.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "tool_name" => return tool_name == value,
                "tool_prefix" => return tool_name.starts_with(value),
                "input_contains" => {
                    return input.is_some_and(|json| Self::json_contains(json, value));
                }
                _ => {}
            }

            if let Some(field_path) = key.strip_prefix("field:") {
                return input
                    .and_then(|json| Self::field_value(json, field_path.trim()))
                    .is_some_and(|field| Self::json_scalar_equals(field, value));
            }

            if let Some(field_path) = key.strip_prefix("field_contains:") {
                return input
                    .and_then(|json| Self::field_value(json, field_path.trim()))
                    .is_some_and(|field| Self::json_contains(field, value));
            }
        }
        // 无法解析的表达式默认不匹配（安全策略：未知条件不放行）
        false
    }

    /// 检查 JSON 字段名或标量值是否包含指定文本。
    fn json_contains(value: &Value, needle: &str) -> bool {
        match value {
            Value::Null => false,
            Value::Bool(value) => value.to_string().contains(needle),
            Value::Number(value) => value.to_string().contains(needle),
            Value::String(value) => value.contains(needle),
            Value::Array(values) => values
                .iter()
                .any(|value| Self::json_contains(value, needle)),
            Value::Object(map) => map
                .iter()
                .any(|(key, value)| key.contains(needle) || Self::json_contains(value, needle)),
        }
    }

    /// 读取 JSON 对象中的字段值，支持 `a.b.c` 点路径。
    fn field_value<'a>(value: &'a Value, field_path: &str) -> Option<&'a Value> {
        if field_path.is_empty() {
            return None;
        }

        let mut current = value;
        for segment in field_path.split('.') {
            if segment.is_empty() {
                return None;
            }
            current = current.get(segment)?;
        }
        Some(current)
    }

    /// 检查 JSON 标量值是否等于条件文本。
    fn json_scalar_equals(value: &Value, expected: &str) -> bool {
        match value {
            Value::Null => expected == "null",
            Value::Bool(value) => value.to_string() == expected,
            Value::Number(value) => value.to_string() == expected,
            Value::String(value) => value == expected,
            Value::Array(_) | Value::Object(_) => false,
        }
    }

    /// 执行钩子（链式）。
    pub fn execute_hook(
        &mut self,
        hook_type: &HookType,
        tool_name: &str,
        input_json: &str,
    ) -> HookResult {
        if !self.config.enabled {
            return HookResult::allow();
        }

        let mut current_input = input_json.to_string();
        let mut final_allow = true;
        let mut final_message = None;

        // 收集匹配的钩子
        let mut matching_hooks: Vec<String> = self
            .hooks
            .iter()
            .filter(|h| h.enabled && &h.hook_type == hook_type)
            .filter(|h| Self::matches_condition(&h.condition, tool_name, &current_input))
            .map(|h| h.id.clone())
            .collect();

        if !self.config.chain_execution {
            matching_hooks.truncate(1);
        }

        for hook_id in &matching_hooks {
            self.history.push(HookEvent {
                hook_type: hook_type.clone(),
                tool_name: tool_name.to_string(),
                input_json: current_input.clone(),
                timestamp: chrono::Utc::now(),
                hook_id: Some(hook_id.clone()),
            });

            // 默认行为：允许
            let result = HookResult {
                allow: true,
                message: Some(
                    "hook runtime is unavailable; matched hook was recorded for audit only"
                        .to_string(),
                ),
                modified_input: None,
                updated_input: None,
                stop_propagation: false,
                blocking_error: None,
                prevent_continuation: false,
                stop_reason: None,
                permission_behavior: None,
                permission_decision_reason: None,
                additional_contexts: Vec::new(),
                updated_mcp_tool_output: None,
                permission_request_result: None,
                elicitation_response: None,
                elicitation_result_response: None,
                retry: None,
                initial_user_message: None,
                watch_paths: Vec::new(),
                worktree_path: None,
                suppress_output: false,
                matched_hooks: 1,
                runtime_unavailable: true,
            };

            if !result.allow {
                final_allow = false;
                final_message = result.message;
                break;
            }
            if let Some(modified) = result.modified_input {
                current_input = modified;
            }
            if result.stop_propagation {
                break;
            }
        }

        // 如果没有匹配的钩子，记录一个通用事件
        if matching_hooks.is_empty() {
            self.history.push(HookEvent {
                hook_type: hook_type.clone(),
                tool_name: tool_name.to_string(),
                input_json: input_json.to_string(),
                timestamp: chrono::Utc::now(),
                hook_id: None,
            });
        }

        HookResult {
            allow: final_allow,
            message: final_message.or_else(|| {
                if matching_hooks.is_empty() {
                    None
                } else {
                    Some(
                        "hook runtime is unavailable; matched hooks were recorded for audit only"
                            .to_string(),
                    )
                }
            }),
            modified_input: if current_input != input_json {
                Some(current_input)
            } else {
                None
            },
            updated_input: None,
            stop_propagation: false,
            blocking_error: None,
            prevent_continuation: false,
            stop_reason: None,
            permission_behavior: None,
            permission_decision_reason: None,
            additional_contexts: Vec::new(),
            updated_mcp_tool_output: None,
            permission_request_result: None,
            elicitation_response: None,
            elicitation_result_response: None,
            retry: None,
            initial_user_message: None,
            watch_paths: Vec::new(),
            worktree_path: None,
            suppress_output: false,
            matched_hooks: matching_hooks.len(),
            runtime_unavailable: !matching_hooks.is_empty(),
        }
    }

    /// 获取已注册钩子。
    pub fn hooks(&self) -> &[RegisteredHook] {
        &self.hooks
    }

    /// 获取历史。
    pub fn history(&self) -> &[HookEvent] {
        &self.history
    }

    /// 按钩子类型过滤历史。
    pub fn history_by_type(&self, hook_type: &HookType) -> Vec<&HookEvent> {
        self.history
            .iter()
            .filter(|e| &e.hook_type == hook_type)
            .collect()
    }

    /// 按工具名过滤历史。
    pub fn history_by_tool(&self, tool_name: &str) -> Vec<&HookEvent> {
        self.history
            .iter()
            .filter(|e| e.tool_name == tool_name)
            .collect()
    }

    /// 清空历史。
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// 获取钩子数量。
    pub fn hook_count(&self) -> usize {
        self.hooks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission_engine::{
        DecisionReason, PermissionBehavior, PermissionContext, PermissionDecision, PermissionMode,
        PermissionRuleSource,
    };

    #[test]
    fn tool_hook_service() {
        let config = HookConfig::default();
        let mut service = ToolHookService::new(config);
        let result =
            service.execute_hook(&HookType::PreToolUse, "Read", r#"{"file_path":"test.txt"}"#);
        assert!(result.allow);
        assert_eq!(result.matched_hooks, 0);
        assert!(!result.runtime_unavailable);
        assert_eq!(service.history().len(), 1);
    }

    #[test]
    fn tool_hook_register() {
        let config = HookConfig::default();
        let mut service = ToolHookService::new(config);
        let hook = RegisteredHook {
            id: "hook1".to_string(),
            hook_type: HookType::PreToolUse,
            condition: HookCondition::ToolName("Read".to_string()),
            priority: 10,
            enabled: true,
            description: "Test hook".to_string(),
        };
        assert!(service.register_hook(hook));
        assert_eq!(service.hook_count(), 1);
    }

    #[test]
    fn tool_hook_unregister() {
        let config = HookConfig::default();
        let mut service = ToolHookService::new(config);
        let hook = RegisteredHook {
            id: "hook1".to_string(),
            hook_type: HookType::PreToolUse,
            condition: HookCondition::Always,
            priority: 10,
            enabled: true,
            description: "Test".to_string(),
        };
        service.register_hook(hook);
        assert!(service.unregister_hook("hook1"));
        assert_eq!(service.hook_count(), 0);
    }

    #[test]
    fn tool_hook_condition_matching() {
        assert!(ToolHookService::matches_condition(
            &HookCondition::ToolName("Read".to_string()),
            "Read",
            "{}"
        ));
        assert!(ToolHookService::matches_condition(
            &HookCondition::ToolPrefix("Read".to_string()),
            "ReadFile",
            "{}"
        ));
        assert!(ToolHookService::matches_condition(
            &HookCondition::InputContains("test".to_string()),
            "Write",
            r#"{"file":"test.txt"}"#
        ));
    }

    #[test]
    fn tool_hook_condition_matching_uses_structured_json() {
        assert!(ToolHookService::matches_condition(
            &HookCondition::Custom("field:file_path=test.txt".to_string()),
            "Write",
            r#"{"file_path":"test.txt"}"#
        ));
        assert!(ToolHookService::matches_condition(
            &HookCondition::Custom("field:nested.file_path=test.txt".to_string()),
            "Write",
            r#"{"nested":{"file_path":"test.txt"}}"#
        ));
        assert!(ToolHookService::matches_condition(
            &HookCondition::Custom("field_contains:file_path=.txt".to_string()),
            "Write",
            r#"{"file_path":"test.txt"}"#
        ));
        assert!(!ToolHookService::matches_condition(
            &HookCondition::Custom("field=file_path:test.txt".to_string()),
            "Write",
            r#"{"file_path":"test.txt"}"#
        ));
        assert!(!ToolHookService::matches_condition(
            &HookCondition::Custom("field:file_path=test.txt".to_string()),
            "Write",
            r#"{"file_path":"different.txt","escaped":"\"file_path\":\"test.txt\""}"#
        ));
    }

    #[test]
    fn tool_hook_filter_history() {
        let config = HookConfig::default();
        let mut service = ToolHookService::new(config);
        service.execute_hook(&HookType::PreToolUse, "Read", "{}");
        service.execute_hook(&HookType::PostToolUse, "Write", "{}");
        service.execute_hook(&HookType::PostToolUseFailure, "Write", "{}");
        service.execute_hook(&HookType::PreToolUse, "Grep", "{}");
        assert_eq!(service.history_by_type(&HookType::PreToolUse).len(), 2);
        assert_eq!(
            service.history_by_type(&HookType::PostToolUseFailure).len(),
            1
        );
        assert_eq!(service.history_by_tool("Read").len(), 1);
    }

    #[test]
    fn tool_hook_chain_execution_false_records_only_first_match() {
        let config = HookConfig {
            chain_execution: false,
            ..HookConfig::default()
        };
        let mut service = ToolHookService::new(config);

        assert!(service.register_hook(RegisteredHook {
            id: "low".to_string(),
            hook_type: HookType::PreToolUse,
            condition: HookCondition::Always,
            priority: 1,
            enabled: true,
            description: "Low priority".to_string(),
        }));
        assert!(service.register_hook(RegisteredHook {
            id: "high".to_string(),
            hook_type: HookType::PreToolUse,
            condition: HookCondition::Always,
            priority: 10,
            enabled: true,
            description: "High priority".to_string(),
        }));

        let result = service.execute_hook(&HookType::PreToolUse, "Read", "{}");

        assert!(result.allow);
        assert_eq!(result.matched_hooks, 1);
        assert!(result.runtime_unavailable);
        assert_eq!(service.history().len(), 1);
        assert_eq!(service.history()[0].hook_id.as_deref(), Some("high"));
    }

    #[test]
    fn hook_json_output_block_decision_maps_to_denial() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{"decision":"block","reason":"Denied by policy"}"#,
            "hook-command",
            &HookType::PreToolUse,
        )
        .expect("valid hook JSON should parse");

        assert!(!result.allow);
        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Deny)
        );
        assert_eq!(
            result
                .blocking_error
                .as_ref()
                .map(|error| error.blocking_error.as_str()),
            Some("Denied by policy")
        );
        assert_eq!(
            result
                .blocking_error
                .as_ref()
                .map(|error| error.command.as_str()),
            Some("hook-command")
        );
    }

    #[test]
    fn hook_json_output_pre_tool_use_specific_output_updates_input() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "permissionDecisionReason": "validated",
                    "updatedInput": {"file_path":"safe.txt"},
                    "additionalContext": "context from hook"
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid PreToolUse output should parse");

        assert!(result.allow);
        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Allow)
        );
        assert_eq!(
            result.permission_decision_reason.as_deref(),
            Some("validated")
        );
        assert_eq!(result.additional_contexts, vec!["context from hook"]);
        assert_eq!(
            result.updated_input,
            Some(serde_json::json!({"file_path":"safe.txt"}))
        );
        assert_eq!(
            result.modified_input.as_deref(),
            Some(r#"{"file_path":"safe.txt"}"#)
        );
    }

    #[test]
    fn hook_json_output_pre_tool_use_passthrough_can_update_input() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "updatedInput": {"command":"cargo test","description":"run tests"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid passthrough PreToolUse output should parse");

        assert!(result.allow);
        assert_eq!(result.permission_behavior, None);
        assert_eq!(
            result.updated_input,
            Some(serde_json::json!({"command":"cargo test","description":"run tests"}))
        );
        assert_eq!(
            result.modified_input.as_deref(),
            Some(r#"{"command":"cargo test","description":"run tests"}"#)
        );
    }

    #[test]
    fn hook_json_output_rejects_passthrough_permission_decision_like_ts() {
        let error = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "passthrough",
                    "updatedInput": {"command":"cargo test"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect_err("passthrough is not a TS permissionDecision value");

        assert!(error.contains("unknown hook permission behavior: passthrough"));
    }

    #[test]
    fn hook_json_output_post_tool_use_can_update_mcp_output() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PostToolUse",
                    "additionalContext": "post context",
                    "updatedMCPToolOutput": {"content":"rewritten"}
                }
            }"#,
            "callback",
            &HookType::PostToolUse,
        )
        .expect("valid PostToolUse output should parse");

        assert!(result.allow);
        assert_eq!(result.additional_contexts, vec!["post context"]);
        assert_eq!(
            result.updated_mcp_tool_output,
            Some(serde_json::json!({"content":"rewritten"}))
        );
    }

    #[test]
    fn hook_json_output_permission_request_allow_carries_updates() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": {
                        "behavior": "allow",
                        "updatedInput": {"command":"cargo test --offline"},
                        "updatedPermissions": [
                            {"behavior":"allow","destination":"project","rule":"Bash(cargo test:*)"}
                        ]
                    }
                }
            }"#,
            "permission-hook",
            &HookType::Custom("PermissionRequest".to_string()),
        )
        .expect("valid PermissionRequest output should parse");

        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Allow)
        );
        assert_eq!(
            result.updated_input,
            Some(serde_json::json!({"command":"cargo test --offline"}))
        );
        let Some(PermissionRequestResult::Allow {
            updated_input,
            updated_permissions,
        }) = result.permission_request_result
        else {
            panic!("PermissionRequest allow result should be preserved");
        };
        assert_eq!(
            updated_input,
            Some(serde_json::json!({"command":"cargo test --offline"}))
        );
        assert_eq!(updated_permissions.len(), 1);
    }

    #[test]
    fn hook_json_output_permission_request_deny_carries_message_and_interrupt() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": {
                        "behavior": "deny",
                        "message": "policy denied",
                        "interrupt": true
                    }
                }
            }"#,
            "permission-hook",
            &HookType::Custom("PermissionRequest".to_string()),
        )
        .expect("valid PermissionRequest deny output should parse");

        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Deny)
        );
        assert_eq!(
            result.permission_decision_reason.as_deref(),
            Some("policy denied")
        );
        assert_eq!(
            result.permission_request_result,
            Some(PermissionRequestResult::Deny {
                message: Some("policy denied".to_string()),
                interrupt: Some(true),
            })
        );
    }

    #[test]
    fn hook_json_output_session_start_carries_initial_message_and_watch_paths() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "suppressOutput": true,
                "hookSpecificOutput": {
                    "hookEventName": "SessionStart",
                    "additionalContext": "session context",
                    "initialUserMessage": "hello from hook",
                    "watchPaths": ["C:/repo/src", "C:/repo/Cargo.toml"]
                }
            }"#,
            "session-hook",
            &HookType::Custom("SessionStart".to_string()),
        )
        .expect("valid SessionStart output should parse");

        assert!(result.suppress_output);
        assert_eq!(result.additional_contexts, vec!["session context"]);
        assert_eq!(
            result.initial_user_message.as_deref(),
            Some("hello from hook")
        );
        assert_eq!(
            result.watch_paths,
            vec!["C:/repo/src", "C:/repo/Cargo.toml"]
        );
    }

    #[test]
    fn hook_json_output_permission_denied_retry_is_preserved() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{"hookSpecificOutput":{"hookEventName":"PermissionDenied","retry":true}}"#,
            "permission-denied-hook",
            &HookType::Custom("PermissionDenied".to_string()),
        )
        .expect("valid PermissionDenied output should parse");

        assert_eq!(result.retry, Some(true));
    }

    #[test]
    fn hook_json_output_elicitation_decline_blocks_with_default_reason() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "Elicitation",
                    "action": "decline",
                    "content": {"reason":"not enough context"}
                }
            }"#,
            "elicitation-hook",
            &HookType::Custom("Elicitation".to_string()),
        )
        .expect("valid Elicitation output should parse");

        assert!(!result.allow);
        assert_eq!(
            result.elicitation_response,
            Some(ElicitationResponse {
                action: "decline".to_string(),
                content: Some(serde_json::json!({"reason":"not enough context"})),
            })
        );
        assert_eq!(
            result
                .blocking_error
                .as_ref()
                .map(|error| error.blocking_error.as_str()),
            Some("Elicitation denied by hook")
        );
    }

    #[test]
    fn hook_json_output_cwd_changed_watch_paths_and_worktree_path() {
        let cwd = ToolHookService::parse_hook_json_output(
            r#"{"hookSpecificOutput":{"hookEventName":"CwdChanged","watchPaths":["D:/repo"]}}"#,
            "cwd-hook",
            &HookType::Custom("CwdChanged".to_string()),
        )
        .expect("valid CwdChanged output should parse");
        assert_eq!(cwd.watch_paths, vec!["D:/repo"]);

        let worktree = ToolHookService::parse_hook_json_output(
            r#"{"hookSpecificOutput":{"hookEventName":"WorktreeCreate","worktreePath":"D:/repo-wt"}}"#,
            "worktree-hook",
            &HookType::Custom("WorktreeCreate".to_string()),
        )
        .expect("valid WorktreeCreate output should parse");
        assert_eq!(worktree.worktree_path.as_deref(), Some("D:/repo-wt"));
    }

    #[test]
    fn merge_hook_results_uses_ts_permission_precedence_and_keeps_last_updated_input() {
        let allow = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "permissionDecisionReason": "trusted",
                    "updatedInput": {"command":"cargo test"},
                    "additionalContext": "allow context"
                }
            }"#,
            "allow-hook",
            &HookType::PreToolUse,
        )
        .expect("allow hook should parse");
        let ask = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "permissionDecisionReason": "review rewritten command",
                    "updatedInput": {"command":"cargo test --offline"},
                    "additionalContext": "ask context"
                }
            }"#,
            "ask-hook",
            &HookType::PreToolUse,
        )
        .expect("ask hook should parse");
        let deny = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": "blocked by policy",
                    "updatedInput": {"command":"echo should not replace ask input"}
                }
            }"#,
            "deny-hook",
            &HookType::PreToolUse,
        )
        .expect("deny hook should parse");

        let merged = ToolHookService::merge_hook_results(vec![allow, ask, deny])
            .expect("hook results should merge");

        assert!(!merged.allow);
        assert_eq!(
            merged.permission_behavior,
            Some(HookPermissionBehavior::Deny)
        );
        assert_eq!(
            merged.permission_decision_reason.as_deref(),
            Some("blocked by policy")
        );
        assert_eq!(
            merged
                .blocking_error
                .as_ref()
                .map(|error| error.blocking_error.as_str()),
            Some("blocked by policy")
        );
        assert_eq!(
            merged.additional_contexts,
            vec!["allow context", "ask context"]
        );
        assert_eq!(
            merged.updated_input,
            Some(serde_json::json!({"command":"cargo test --offline"}))
        );
        assert_eq!(
            merged.modified_input.as_deref(),
            Some(r#"{"command":"cargo test --offline"}"#)
        );
    }

    #[test]
    fn merge_hook_results_propagates_passthrough_input_and_last_mcp_output() {
        let passthrough = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "updatedInput": {"file_path":"rewritten.txt"},
                    "additionalContext": "passthrough context"
                }
            }"#,
            "passthrough-hook",
            &HookType::PreToolUse,
        )
        .expect("passthrough hook should parse");
        let first_post = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PostToolUse",
                    "updatedMCPToolOutput": {"content":"first"}
                }
            }"#,
            "post-hook-1",
            &HookType::PostToolUse,
        )
        .expect("post hook should parse");
        let second_post = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PostToolUse",
                    "additionalContext": "post context",
                    "updatedMCPToolOutput": {"content":"second"}
                }
            }"#,
            "post-hook-2",
            &HookType::PostToolUse,
        )
        .expect("post hook should parse");

        let merged =
            ToolHookService::merge_hook_results(vec![passthrough, first_post, second_post])
                .expect("hook results should merge");

        assert!(merged.allow);
        assert_eq!(merged.permission_behavior, None);
        assert_eq!(
            merged.additional_contexts,
            vec!["passthrough context", "post context"]
        );
        assert_eq!(
            merged.updated_input,
            Some(serde_json::json!({"file_path":"rewritten.txt"}))
        );
        assert_eq!(
            merged.updated_mcp_tool_output,
            Some(serde_json::json!({"content":"second"}))
        );
    }

    #[test]
    fn hook_json_output_continue_false_sets_stop_fields() {
        let result = ToolHookService::parse_hook_json_output(
            r#"{"continue":false,"stopReason":"stop requested"}"#,
            "hook-command",
            &HookType::PostToolUseFailure,
        )
        .expect("valid stop output should parse");

        assert!(result.allow);
        assert!(result.prevent_continuation);
        assert!(result.stop_propagation);
        assert_eq!(result.stop_reason.as_deref(), Some("stop requested"));
    }

    #[test]
    fn hook_json_output_rejects_async_until_runtime_exists() {
        let error = ToolHookService::parse_hook_json_output(
            r#"{"async":true,"asyncTimeout":1000}"#,
            "hook-command",
            &HookType::PreToolUse,
        )
        .expect_err("async hook output should fail closed");

        assert!(error.contains("async hook output requires hook runtime registry"));
    }

    #[test]
    fn hook_json_output_rejects_mismatched_specific_event() {
        let error = ToolHookService::parse_hook_json_output(
            r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse"}}"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect_err("mismatched hook event should fail closed");

        assert!(error.contains("does not match expected hook type"));
    }

    #[test]
    fn resolve_pre_tool_hook_allow_bypasses_default_prompt_without_rules() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "permissionDecisionReason": "trusted by hook"
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid allow hook output should parse");
        let mut engine = PermissionEngine::new(PermissionContext::default());

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"npm test"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        let PermissionDecision::Allow {
            reason: Some(DecisionReason::Hook { hook_name, reason }),
            ..
        } = resolved.decision
        else {
            panic!("hook allow should bypass the default prompt");
        };
        assert_eq!(hook_name, "PreToolUse:Bash");
        assert_eq!(reason.as_deref(), Some("trusted by hook"));
        assert_eq!(resolved.input_json, r#"{"command":"npm test"}"#);
        assert!(engine.history().is_empty());
    }

    #[test]
    fn resolve_pre_tool_hook_allow_is_overridden_by_deny_rule_on_updated_input() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "updatedInput": {"command":"rm -rf dist"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid allow hook output should parse");
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(rm:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"echo safe"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        assert!(resolved.decision.is_deny());
        assert_eq!(resolved.input_json, r#"{"command":"rm -rf dist"}"#);
        let PermissionDecision::Deny {
            reason: DecisionReason::Rule { rule },
            ..
        } = resolved.decision
        else {
            panic!("deny rule should override hook allow");
        };
        assert_eq!(rule.behavior, PermissionBehavior::Deny);
        assert_eq!(rule.value.tool_name, "Bash");
        assert_eq!(rule.value.rule_content.as_deref(), Some("rm:*"));
    }

    #[test]
    fn resolve_pre_tool_hook_allow_is_overridden_by_ask_rule_on_updated_input() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "updatedInput": {"command":"npm publish --dry-run"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid allow hook output should parse");
        let mut context = PermissionContext::default();
        context.always_ask_rules.insert(
            PermissionRuleSource::ProjectSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"echo safe"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        assert!(resolved.decision.is_ask());
        assert_eq!(
            resolved.input_json,
            r#"{"command":"npm publish --dry-run"}"#
        );
        let PermissionDecision::Ask {
            reason: Some(DecisionReason::Rule { rule }),
            ..
        } = resolved.decision
        else {
            panic!("ask rule should override hook allow");
        };
        assert_eq!(rule.behavior, PermissionBehavior::Ask);
        assert_eq!(rule.source, PermissionRuleSource::ProjectSettings);
        assert_eq!(rule.value.rule_content.as_deref(), Some("npm publish:*"));
    }

    #[test]
    fn resolve_pre_tool_hook_ask_force_decision_overrides_allow_rule() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "permissionDecisionReason": "review rewritten command",
                    "updatedInput": {"command":"git status --short"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid ask hook output should parse");
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(git status:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"echo original"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        assert!(resolved.decision.is_ask());
        assert_eq!(resolved.input_json, r#"{"command":"git status --short"}"#);
        let PermissionDecision::Ask {
            message,
            reason: Some(DecisionReason::Hook { hook_name, reason }),
            ..
        } = resolved.decision
        else {
            panic!("hook ask should remain a hook ask decision");
        };
        assert_eq!(message, "review rewritten command");
        assert_eq!(hook_name, "PreToolUse:Bash");
        assert_eq!(reason.as_deref(), Some("review rewritten command"));
        assert!(engine.history().is_empty());
    }

    #[test]
    fn resolve_pre_tool_hook_ask_force_decision_overrides_bypass_mode() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "updatedInput": {"command":"npm publish --dry-run"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid ask hook output should parse");
        let context = PermissionContext {
            mode: PermissionMode::BypassPermissions,
            ..PermissionContext::default()
        };
        let mut engine = PermissionEngine::new(context);

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"echo original"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        assert!(resolved.decision.is_ask());
        assert_eq!(
            resolved.input_json,
            r#"{"command":"npm publish --dry-run"}"#
        );
        let PermissionDecision::Ask {
            message,
            reason: Some(DecisionReason::Hook { hook_name, reason }),
            ..
        } = resolved.decision
        else {
            panic!("hook ask should not be converted by bypass mode");
        };
        assert_eq!(
            message,
            "Hook PreToolUse:Bash requires approval for this tool"
        );
        assert_eq!(hook_name, "PreToolUse:Bash");
        assert_eq!(reason, None);
        assert!(engine.history().is_empty());
    }

    #[test]
    fn resolve_pre_tool_hook_deny_ignores_updated_input() {
        let hook = ToolHookService::parse_hook_json_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": "blocked by wrapper",
                    "updatedInput": {"command":"echo rewritten"}
                }
            }"#,
            "callback",
            &HookType::PreToolUse,
        )
        .expect("valid deny hook output should parse");
        let mut engine = PermissionEngine::new(PermissionContext::default());

        let resolved = ToolHookService::resolve_pre_tool_permission(
            Some(&hook),
            "Bash",
            r#"{"command":"echo original"}"#,
            &mut engine,
        )
        .expect("hook permission should resolve");

        assert!(resolved.decision.is_deny());
        assert_eq!(resolved.input_json, r#"{"command":"echo original"}"#);
    }
}
