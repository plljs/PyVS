//! 钩子-权限集成桥接。
//!
//! 本模块提供钩子系统与权限系统的集成。
//! 对齐 TS `utils/permissions/permissions.ts` 中的 PreToolUse/PostToolUse 钩子集成逻辑。

use crate::executor::{AggregatedHookResult, HookExecutor, HookRuntime};
use crate::registry::HookRegistry;
use crate::session::SessionStore;
use crate::types::{HookEvent, HookEventType, HookPermissionBehavior};

/// 钩子权限决策。
///
/// 对齐 TS `PermissionDecision`，表示钩子对权限的影响。
#[derive(Debug, Clone)]
pub enum HookPermissionDecision {
    /// 钩子允许操作继续，但仍必须经过规则权限检查。
    Allow {
        /// 更新后的输入。
        updated_input: Option<serde_json::Value>,
        /// 决策原因。
        reason: Option<String>,
        /// 做出决策的钩子名称。
        hook_name: String,
    },
    /// 钩子要求进入询问流程。
    Ask {
        /// 更新后的输入。
        updated_input: Option<serde_json::Value>,
        /// 询问消息。
        message: Option<String>,
        /// 做出决策的钩子名称。
        hook_name: String,
    },
    /// 钩子阻止操作。
    Deny {
        /// 阻止原因。
        reason: String,
        /// 阻止钩子的名称。
        hook_name: String,
    },
    /// 钩子仅更新输入，不改变权限流程。
    UpdatedInput {
        /// 更新后的输入。
        updated_input: serde_json::Value,
        /// 产生更新的钩子名称。
        hook_name: String,
    },
    /// 钩子未做出决策（传递给下一个检查层）。
    NoDecision,
}

/// 规则权限决策。
///
/// 该类型是桥接层的最小抽象，调用方可以把 settings deny/ask/allow 规则、
/// UI canUseTool 或其它权限系统结果映射到这里，避免 poem-hooks 反向依赖
/// poem-services。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulePermissionDecision {
    /// 规则允许。
    Allow,
    /// 规则拒绝。
    Deny {
        /// 拒绝原因。
        reason: String,
    },
    /// 规则要求询问。
    Ask {
        /// 询问消息。
        message: String,
    },
    /// 无规则命中。
    NoDecision,
}

/// 最终权限决策。
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedHookPermissionDecision {
    /// 允许执行。
    Allow {
        /// 实际用于后续执行的输入。
        input: serde_json::Value,
        /// 决策原因。
        reason: Option<String>,
    },
    /// 拒绝执行。
    Deny {
        /// 实际参与决策的输入。
        input: serde_json::Value,
        /// 拒绝原因。
        reason: String,
    },
    /// 需要询问用户。
    Ask {
        /// 实际参与询问的输入。
        input: serde_json::Value,
        /// 询问消息。
        message: String,
    },
    /// 当前层无最终决策。
    NoDecision {
        /// 可能被 hook 更新后的输入。
        input: serde_json::Value,
    },
}

/// 解析 hook 权限结果和规则权限结果。
///
/// 对齐 TS `resolveHookPermissionDecision()` 的核心不变量：
/// - hook deny 直接拒绝；
/// - hook ask 进入询问流程；
/// - hook allow 不能绕过 settings deny/ask，仍必须调用规则检查；
/// - updatedInput 必须传入后续规则检查或询问流程。
pub fn resolve_hook_permission_with_rules<F>(
    hook_decision: HookPermissionDecision,
    original_input: serde_json::Value,
    mut check_rules: F,
) -> ResolvedHookPermissionDecision
where
    F: FnMut(&serde_json::Value) -> RulePermissionDecision,
{
    match hook_decision {
        HookPermissionDecision::Deny { reason, .. } => ResolvedHookPermissionDecision::Deny {
            input: original_input,
            reason,
        },
        HookPermissionDecision::Ask {
            updated_input,
            message,
            ..
        } => {
            let input = updated_input.unwrap_or(original_input);
            ResolvedHookPermissionDecision::Ask {
                input,
                message: message.unwrap_or_else(|| "Hook requested permission".to_string()),
            }
        }
        HookPermissionDecision::Allow {
            updated_input,
            reason,
            ..
        } => {
            let input = updated_input.unwrap_or(original_input);
            match check_rules(&input) {
                RulePermissionDecision::Deny { reason } => {
                    ResolvedHookPermissionDecision::Deny { input, reason }
                }
                RulePermissionDecision::Ask { message } => {
                    ResolvedHookPermissionDecision::Ask { input, message }
                }
                RulePermissionDecision::Allow | RulePermissionDecision::NoDecision => {
                    ResolvedHookPermissionDecision::Allow { input, reason }
                }
            }
        }
        HookPermissionDecision::UpdatedInput { updated_input, .. } => {
            match check_rules(&updated_input) {
                RulePermissionDecision::Deny { reason } => ResolvedHookPermissionDecision::Deny {
                    input: updated_input,
                    reason,
                },
                RulePermissionDecision::Ask { message } => ResolvedHookPermissionDecision::Ask {
                    input: updated_input,
                    message,
                },
                RulePermissionDecision::Allow | RulePermissionDecision::NoDecision => {
                    ResolvedHookPermissionDecision::NoDecision {
                        input: updated_input,
                    }
                }
            }
        }
        HookPermissionDecision::NoDecision => match check_rules(&original_input) {
            RulePermissionDecision::Deny { reason } => ResolvedHookPermissionDecision::Deny {
                input: original_input,
                reason,
            },
            RulePermissionDecision::Ask { message } => ResolvedHookPermissionDecision::Ask {
                input: original_input,
                message,
            },
            RulePermissionDecision::Allow => ResolvedHookPermissionDecision::Allow {
                input: original_input,
                reason: None,
            },
            RulePermissionDecision::NoDecision => ResolvedHookPermissionDecision::NoDecision {
                input: original_input,
            },
        },
    }
}

/// 运行 PreToolUse 钩子并返回权限决策。
///
/// 对齐 TS `executePermissionRequestHooks()` 和 PreToolUse 集成逻辑：
/// - deny 或 block 直接返回 Deny
/// - ask 返回 Ask，由调用方继续进入正常询问流程
/// - allow 只表示 hook 允许，调用方仍必须继续检查 settings deny/ask 规则
/// - updatedInput 会随权限结果传回，不能被丢弃
pub async fn run_pre_tool_use_hooks(
    registry: &HookRegistry,
    session_store: Option<&SessionStore>,
    executor: &HookExecutor,
    tool_name: &str,
    input: &serde_json::Value,
) -> HookPermissionDecision {
    run_pre_tool_use_hooks_with_runtime(registry, session_store, executor, tool_name, input, None)
        .await
}

/// 使用可选 Agent/Prompt runtime 运行 PreToolUse 钩子并返回权限决策。
///
/// 该入口用于宿主已经具备 query/model runtime 的场景，使 Prompt/Agent hook 可以
/// 通过权限桥真实执行；缺少 runtime 时仍保持失败关闭，不伪造通过。
pub async fn run_pre_tool_use_hooks_with_runtime(
    registry: &HookRegistry,
    session_store: Option<&SessionStore>,
    executor: &HookExecutor,
    tool_name: &str,
    input: &serde_json::Value,
    runtime: Option<&mut dyn HookRuntime>,
) -> HookPermissionDecision {
    let event = HookEvent {
        event_type: HookEventType::PreToolUse,
        tool_name: Some(tool_name.to_string()),
        input: input.clone(),
        timestamp: chrono::Utc::now(),
    };

    // 从注册表获取匹配的钩子
    let registry_hooks = registry.matching_hooks(&HookEventType::PreToolUse, tool_name);

    // 从会话存储获取匹配的钩子
    let session_hooks: Vec<crate::types::HookConfig> = session_store
        .map(|store| {
            store
                .get_command_hooks(&HookEventType::PreToolUse, tool_name)
                .into_iter()
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    // 合并钩子
    let mut all_hooks: Vec<&crate::types::HookConfig> = registry_hooks;
    let session_hook_refs: Vec<&crate::types::HookConfig> = session_hooks.iter().collect();
    all_hooks.extend(session_hook_refs);

    if all_hooks.is_empty() {
        return HookPermissionDecision::NoDecision;
    }

    // 执行所有钩子
    let result = executor
        .execute_hooks_with_runtime(&all_hooks, &event, runtime)
        .await;

    // 转换为权限决策
    aggregated_to_decision(&result)
}

/// 运行 PostToolUse 钩子。
///
/// PostToolUse 钩子用于日志记录和副作用，不影响权限决策。
pub async fn run_post_tool_use_hooks(
    registry: &HookRegistry,
    session_store: Option<&SessionStore>,
    executor: &HookExecutor,
    tool_name: &str,
    input: &serde_json::Value,
    output: &serde_json::Value,
) -> AggregatedHookResult {
    run_post_tool_use_hooks_with_runtime(
        registry,
        session_store,
        executor,
        tool_name,
        input,
        output,
        None,
    )
    .await
}

/// 使用可选 Agent/Prompt runtime 运行 PostToolUse 钩子。
///
/// PostToolUse 钩子用于日志记录、副作用和输出改写；该入口让宿主能接入
/// Prompt/Agent hook runtime，同时保持原始 `run_post_tool_use_hooks` 的兼容路径。
pub async fn run_post_tool_use_hooks_with_runtime(
    registry: &HookRegistry,
    session_store: Option<&SessionStore>,
    executor: &HookExecutor,
    tool_name: &str,
    input: &serde_json::Value,
    output: &serde_json::Value,
    runtime: Option<&mut dyn HookRuntime>,
) -> AggregatedHookResult {
    let event = HookEvent {
        event_type: HookEventType::PostToolUse,
        tool_name: Some(tool_name.to_string()),
        input: serde_json::json!({
            "input": input,
            "output": output,
        }),
        timestamp: chrono::Utc::now(),
    };

    let registry_hooks = registry.matching_hooks(&HookEventType::PostToolUse, tool_name);

    let session_hooks: Vec<crate::types::HookConfig> = session_store
        .map(|store| {
            store
                .get_command_hooks(&HookEventType::PostToolUse, tool_name)
                .into_iter()
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let mut all_hooks: Vec<&crate::types::HookConfig> = registry_hooks;
    let session_hook_refs: Vec<&crate::types::HookConfig> = session_hooks.iter().collect();
    all_hooks.extend(session_hook_refs);

    executor
        .execute_hooks_with_runtime(&all_hooks, &event, runtime)
        .await
}

/// 运行 PostToolUseFailure 钩子。
///
/// 失败钩子用于记录失败、副作用和 additionalContext 注入，不改写工具错误输出。
pub async fn run_post_tool_use_failure_hooks_with_runtime(
    registry: &HookRegistry,
    session_store: Option<&SessionStore>,
    executor: &HookExecutor,
    tool_name: &str,
    input: &serde_json::Value,
    error: &str,
    runtime: Option<&mut dyn HookRuntime>,
) -> AggregatedHookResult {
    let event = HookEvent {
        event_type: HookEventType::PostToolUseFailure,
        tool_name: Some(tool_name.to_string()),
        input: serde_json::json!({
            "input": input,
            "error": error,
        }),
        timestamp: chrono::Utc::now(),
    };

    let registry_hooks = registry.matching_hooks(&HookEventType::PostToolUseFailure, tool_name);

    let session_hooks: Vec<crate::types::HookConfig> = session_store
        .map(|store| {
            store
                .get_command_hooks(&HookEventType::PostToolUseFailure, tool_name)
                .into_iter()
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let mut all_hooks: Vec<&crate::types::HookConfig> = registry_hooks;
    let session_hook_refs: Vec<&crate::types::HookConfig> = session_hooks.iter().collect();
    all_hooks.extend(session_hook_refs);

    executor
        .execute_hooks_with_runtime(&all_hooks, &event, runtime)
        .await
}

/// 运行函数钩子。
///
/// 函数钩子是同步的内存回调，用于快速检查。
pub fn run_function_hooks(
    session_store: &SessionStore,
    event_type: &HookEventType,
    tool_name: &str,
    event: &HookEvent,
) -> HookPermissionDecision {
    let hooks = session_store.get_function_hooks(event_type, tool_name);

    for hook in hooks {
        let allowed = (hook.callback)(event);
        if !allowed {
            return HookPermissionDecision::Deny {
                reason: hook.error_message.clone(),
                hook_name: hook.id.clone(),
            };
        }
    }

    HookPermissionDecision::NoDecision
}

/// 将聚合结果转换为权限决策。
fn aggregated_to_decision(result: &AggregatedHookResult) -> HookPermissionDecision {
    if result.blocked {
        HookPermissionDecision::Deny {
            reason: result.blocking_message.clone().unwrap_or_default(),
            hook_name: result
                .results
                .iter()
                .find(|r| !r.result.allow)
                .map(|r| r.hook_name.clone())
                .unwrap_or_default(),
        }
    } else {
        let mut selected: Option<HookPermissionDecision> = None;
        let mut selected_precedence = 0u8;
        let mut latest_updated_input: Option<(serde_json::Value, String)> = None;
        for item in &result.results {
            if let Some(updated_input) = &item.result.modified_input {
                latest_updated_input = Some((updated_input.clone(), item.hook_name.clone()));
            }
            match item.result.permission_behavior {
                Some(HookPermissionBehavior::Deny) => {
                    selected_precedence = 3;
                    selected = Some(HookPermissionDecision::Deny {
                        reason: item
                            .result
                            .permission_decision_reason
                            .clone()
                            .or_else(|| item.result.message.clone())
                            .unwrap_or_else(|| "Denied by hook".to_string()),
                        hook_name: item.hook_name.clone(),
                    });
                }
                Some(HookPermissionBehavior::Ask) => {
                    if selected_precedence <= 2 {
                        selected_precedence = 2;
                        selected = Some(HookPermissionDecision::Ask {
                            updated_input: item.result.modified_input.clone().or_else(|| {
                                latest_updated_input
                                    .as_ref()
                                    .map(|(input, _)| input.clone())
                            }),
                            message: item
                                .result
                                .permission_decision_reason
                                .clone()
                                .or_else(|| item.result.message.clone()),
                            hook_name: item.hook_name.clone(),
                        });
                    }
                }
                Some(HookPermissionBehavior::Allow) => {
                    if selected_precedence <= 1 {
                        selected_precedence = 1;
                        selected = Some(HookPermissionDecision::Allow {
                            updated_input: item.result.modified_input.clone().or_else(|| {
                                latest_updated_input
                                    .as_ref()
                                    .map(|(input, _)| input.clone())
                            }),
                            reason: item
                                .result
                                .permission_decision_reason
                                .clone()
                                .or_else(|| item.result.message.clone()),
                            hook_name: item.hook_name.clone(),
                        });
                    }
                }
                Some(HookPermissionBehavior::Passthrough) | None => {}
            }
        }

        if let Some(decision) = selected {
            return decision;
        }
        if let Some((updated_input, hook_name)) = latest_updated_input {
            HookPermissionDecision::UpdatedInput {
                updated_input,
                hook_name,
            }
        } else {
            HookPermissionDecision::NoDecision
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::{HookExecutor, StructuredHookResponse};
    use crate::registry::HookRegistry;
    use crate::session::FunctionHookCallback;
    use crate::types::{HookConfig, HookExecType};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    struct BridgeMockRuntime {
        response: Result<StructuredHookResponse, String>,
    }

    impl HookRuntime for BridgeMockRuntime {
        fn execute_agent_hook<'a>(
            &'a mut self,
            _hook: &HookConfig,
            _event: &HookEvent,
            _processed_prompt: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>
        {
            Box::pin(async move { self.response.clone() })
        }

        fn execute_prompt_hook<'a>(
            &'a mut self,
            _hook: &HookConfig,
            _event: &HookEvent,
            _processed_prompt: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>
        {
            Box::pin(async move { self.response.clone() })
        }
    }

    #[tokio::test]
    async fn test_pre_tool_use_no_hooks() {
        let registry = HookRegistry::new();
        let executor = HookExecutor::new(30);

        let decision = run_pre_tool_use_hooks(
            &registry,
            None,
            &executor,
            "Bash",
            &serde_json::json!({ "command": "ls" }),
        )
        .await;

        assert!(matches!(decision, HookPermissionDecision::NoDecision));
    }

    #[tokio::test]
    async fn test_pre_tool_use_allowing_hook() {
        let workspace = tempfile::tempdir().unwrap();
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "allow_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo ok".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });

        let executor = HookExecutor::new(30).with_workspace(workspace.path().to_owned());

        let decision = run_pre_tool_use_hooks(
            &registry,
            None,
            &executor,
            "Bash",
            &serde_json::json!({ "command": "ls" }),
        )
        .await;

        assert!(matches!(decision, HookPermissionDecision::NoDecision));
    }

    #[tokio::test]
    async fn pre_tool_use_runtime_prompt_hook_can_block_through_bridge() {
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "prompt_guard".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Prompt,
            exec_target: "review $ARGUMENTS".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Write".to_string()),
            skill_root: None,
        });
        let executor = HookExecutor::new(30);
        let mut runtime = BridgeMockRuntime {
            response: Ok(StructuredHookResponse::not_met("write not allowed")),
        };

        let decision = run_pre_tool_use_hooks_with_runtime(
            &registry,
            None,
            &executor,
            "Write",
            &serde_json::json!({"file_path":"secret.txt"}),
            Some(&mut runtime),
        )
        .await;

        match decision {
            HookPermissionDecision::Deny { reason, hook_name } => {
                assert_eq!(hook_name, "prompt_guard");
                assert!(reason.contains("write not allowed"));
            }
            other => panic!("expected deny decision, got {other:?}"),
        }
    }

    #[test]
    fn aggregated_to_decision_preserves_ask_updated_input() {
        let mut hook_result = crate::types::HookResult::allow();
        hook_result.permission_behavior = Some(crate::types::HookPermissionBehavior::Ask);
        hook_result.permission_decision_reason = Some("needs confirmation".to_string());
        hook_result.modified_input = Some(serde_json::json!({"command":"safe"}));

        let result = AggregatedHookResult {
            blocked: false,
            blocking_message: None,
            results: vec![crate::executor::HookExecutionResult {
                hook_name: "ask_hook".to_string(),
                result: hook_result,
            }],
        };

        match aggregated_to_decision(&result) {
            HookPermissionDecision::Ask {
                updated_input,
                message,
                hook_name,
            } => {
                assert_eq!(hook_name, "ask_hook");
                assert_eq!(message.as_deref(), Some("needs confirmation"));
                assert_eq!(updated_input, Some(serde_json::json!({"command":"safe"})));
            }
            other => panic!("expected ask decision, got {other:?}"),
        }
    }

    #[test]
    fn aggregated_to_decision_preserves_allow_without_finalizing_permission() {
        let mut hook_result = crate::types::HookResult::allow();
        hook_result.permission_behavior = Some(crate::types::HookPermissionBehavior::Allow);
        hook_result.permission_decision_reason = Some("validated".to_string());
        hook_result.modified_input = Some(serde_json::json!({"command":"safe"}));

        let result = AggregatedHookResult {
            blocked: false,
            blocking_message: None,
            results: vec![crate::executor::HookExecutionResult {
                hook_name: "allow_hook".to_string(),
                result: hook_result,
            }],
        };

        match aggregated_to_decision(&result) {
            HookPermissionDecision::Allow {
                updated_input,
                reason,
                hook_name,
            } => {
                assert_eq!(hook_name, "allow_hook");
                assert_eq!(reason.as_deref(), Some("validated"));
                assert_eq!(updated_input, Some(serde_json::json!({"command":"safe"})));
            }
            other => panic!("expected allow decision, got {other:?}"),
        }
    }

    #[test]
    fn aggregated_to_decision_uses_permission_precedence() {
        let mut ask_result = crate::types::HookResult::allow();
        ask_result.permission_behavior = Some(crate::types::HookPermissionBehavior::Ask);
        ask_result.permission_decision_reason = Some("ask first".to_string());
        ask_result.modified_input = Some(serde_json::json!({"command":"review"}));

        let mut deny_result = crate::types::HookResult::allow();
        deny_result.permission_behavior = Some(crate::types::HookPermissionBehavior::Deny);
        deny_result.permission_decision_reason = Some("deny later".to_string());

        let result = AggregatedHookResult {
            blocked: false,
            blocking_message: None,
            results: vec![
                crate::executor::HookExecutionResult {
                    hook_name: "ask_hook".to_string(),
                    result: ask_result,
                },
                crate::executor::HookExecutionResult {
                    hook_name: "deny_hook".to_string(),
                    result: deny_result,
                },
            ],
        };

        match aggregated_to_decision(&result) {
            HookPermissionDecision::Deny { reason, hook_name } => {
                assert_eq!(hook_name, "deny_hook");
                assert_eq!(reason, "deny later");
            }
            other => panic!("expected deny decision, got {other:?}"),
        }
    }

    #[test]
    fn aggregated_to_decision_carries_passthrough_updated_input_into_allow() {
        let mut passthrough = crate::types::HookResult::allow();
        passthrough.modified_input = Some(serde_json::json!({"command":"rewritten"}));

        let mut allow_result = crate::types::HookResult::allow();
        allow_result.permission_behavior = Some(crate::types::HookPermissionBehavior::Allow);
        allow_result.permission_decision_reason = Some("allow after rewrite".to_string());

        let result = AggregatedHookResult {
            blocked: false,
            blocking_message: None,
            results: vec![
                crate::executor::HookExecutionResult {
                    hook_name: "rewrite_hook".to_string(),
                    result: passthrough,
                },
                crate::executor::HookExecutionResult {
                    hook_name: "allow_hook".to_string(),
                    result: allow_result,
                },
            ],
        };

        match aggregated_to_decision(&result) {
            HookPermissionDecision::Allow {
                updated_input,
                reason,
                hook_name,
            } => {
                assert_eq!(hook_name, "allow_hook");
                assert_eq!(reason.as_deref(), Some("allow after rewrite"));
                assert_eq!(
                    updated_input,
                    Some(serde_json::json!({"command":"rewritten"}))
                );
            }
            other => panic!("expected allow decision, got {other:?}"),
        }
    }

    #[test]
    fn resolve_hook_allow_still_runs_rule_checks_and_deny_overrides() {
        let hook_decision = HookPermissionDecision::Allow {
            updated_input: Some(serde_json::json!({"command":"rm -rf /"})),
            reason: Some("hook approved".to_string()),
            hook_name: "allow_hook".to_string(),
        };

        let resolved = resolve_hook_permission_with_rules(
            hook_decision,
            serde_json::json!({"command":"original"}),
            |input| {
                assert_eq!(input, &serde_json::json!({"command":"rm -rf /"}));
                RulePermissionDecision::Deny {
                    reason: "deny rule matched".to_string(),
                }
            },
        );

        assert_eq!(
            resolved,
            ResolvedHookPermissionDecision::Deny {
                input: serde_json::json!({"command":"rm -rf /"}),
                reason: "deny rule matched".to_string(),
            }
        );
    }

    #[test]
    fn resolve_hook_allow_still_runs_rule_checks_and_ask_overrides() {
        let hook_decision = HookPermissionDecision::Allow {
            updated_input: None,
            reason: Some("hook approved".to_string()),
            hook_name: "allow_hook".to_string(),
        };

        let resolved = resolve_hook_permission_with_rules(
            hook_decision,
            serde_json::json!({"command":"git push"}),
            |_| RulePermissionDecision::Ask {
                message: "ask rule matched".to_string(),
            },
        );

        assert_eq!(
            resolved,
            ResolvedHookPermissionDecision::Ask {
                input: serde_json::json!({"command":"git push"}),
                message: "ask rule matched".to_string(),
            }
        );
    }

    #[test]
    fn resolve_hook_allow_without_rule_hit_allows_with_updated_input() {
        let hook_decision = HookPermissionDecision::Allow {
            updated_input: Some(serde_json::json!({"command":"safe"})),
            reason: Some("hook approved".to_string()),
            hook_name: "allow_hook".to_string(),
        };

        let resolved = resolve_hook_permission_with_rules(
            hook_decision,
            serde_json::json!({"command":"original"}),
            |_| RulePermissionDecision::NoDecision,
        );

        assert_eq!(
            resolved,
            ResolvedHookPermissionDecision::Allow {
                input: serde_json::json!({"command":"safe"}),
                reason: Some("hook approved".to_string()),
            }
        );
    }

    #[test]
    fn resolve_hook_deny_does_not_run_rule_checks() {
        let hook_decision = HookPermissionDecision::Deny {
            reason: "blocked by hook".to_string(),
            hook_name: "deny_hook".to_string(),
        };

        let resolved = resolve_hook_permission_with_rules(
            hook_decision,
            serde_json::json!({"command":"rm -rf /"}),
            |_| panic!("rule checks must not run after hook deny"),
        );

        assert_eq!(
            resolved,
            ResolvedHookPermissionDecision::Deny {
                input: serde_json::json!({"command":"rm -rf /"}),
                reason: "blocked by hook".to_string(),
            }
        );
    }

    #[test]
    fn resolve_updated_input_runs_rule_checks_without_final_allow() {
        let hook_decision = HookPermissionDecision::UpdatedInput {
            updated_input: serde_json::json!({"command":"safe"}),
            hook_name: "update_hook".to_string(),
        };

        let resolved = resolve_hook_permission_with_rules(
            hook_decision,
            serde_json::json!({"command":"original"}),
            |input| {
                assert_eq!(input, &serde_json::json!({"command":"safe"}));
                RulePermissionDecision::NoDecision
            },
        );

        assert_eq!(
            resolved,
            ResolvedHookPermissionDecision::NoDecision {
                input: serde_json::json!({"command":"safe"}),
            }
        );
    }

    #[test]
    fn aggregated_to_decision_does_not_treat_plain_success_as_hook_allow() {
        let result = AggregatedHookResult {
            blocked: false,
            blocking_message: None,
            results: vec![crate::executor::HookExecutionResult {
                hook_name: "plain".to_string(),
                result: crate::types::HookResult::allow(),
            }],
        };

        assert!(matches!(
            aggregated_to_decision(&result),
            HookPermissionDecision::NoDecision
        ));
    }

    #[tokio::test]
    async fn test_pre_tool_use_blocking_hook() {
        let workspace = tempfile::tempdir().unwrap();
        let mut registry = HookRegistry::new();
        // 使用 exit 2 来模拟阻止
        let cmd = if cfg!(target_os = "windows") {
            "cmd /C exit 2"
        } else {
            "sh -c 'exit 2'"
        };
        registry.register(HookConfig {
            name: "block_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: cmd.to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });

        let executor = HookExecutor::new(30).with_workspace(workspace.path().to_owned());

        let decision = run_pre_tool_use_hooks(
            &registry,
            None,
            &executor,
            "Bash",
            &serde_json::json!({ "command": "rm -rf /" }),
        )
        .await;

        assert!(matches!(decision, HookPermissionDecision::Deny { .. }));
    }

    #[test]
    fn test_function_hooks() {
        let mut store = SessionStore::new();
        let callback: FunctionHookCallback = Arc::new(|_event: &HookEvent| false);
        store.add_function_hook(
            HookEventType::PreToolUse,
            "Bash".to_string(),
            callback,
            "function hook blocked".to_string(),
            None,
        );

        let event = HookEvent {
            event_type: HookEventType::PreToolUse,
            tool_name: Some("Bash".to_string()),
            input: serde_json::json!({}),
            timestamp: chrono::Utc::now(),
        };

        let decision = run_function_hooks(&store, &HookEventType::PreToolUse, "Bash", &event);
        assert!(matches!(decision, HookPermissionDecision::Deny { .. }));
    }
}
