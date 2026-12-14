//! PoemAI Rust core 实现模块。
//!
//! 本 crate 提供后端抽象、测试 core 和真实 query loop 边界。真实 query loop 会调用
//! 注入的模型 provider，并为工具链接入保留严格的协议事件边界。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

pub mod ask_user;
pub mod design_system;
pub mod doom_loop_audit;
pub mod permission_gate;
pub mod plan_mode;
pub mod prompts;
pub mod worktree;

// 重导出 prompts 模块的常量与边界标记。
// 注意：系统提示拼接由 `poem-cli` 的 `build_default_system_prompt_with_mcp_providers` 完成，
// 本模块仅提供静态/动态段常量与边界标记，不再暴露已删除的装配器。
pub use prompts::{
    SECTION_BRIEF, SECTION_CAPABILITIES, SECTION_CONSTRAINTS, SECTION_CYBER_RISK,
    SECTION_FUNCTION_RESULT_CLEARING, SECTION_MEMORY_GUIDELINES, SECTION_OUTPUT_STYLE,
    SECTION_PROACTIVE, SECTION_RISK_ACTIONS, SECTION_ROLE, SECTION_SAFETY_RECOVERY,
    SECTION_SCRATCHPAD, SECTION_SECURITY, SECTION_SESSION_GUIDANCE, SECTION_TOKEN_BUDGET,
    SECTION_TOOLS_GUIDELINES, SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
};

pub mod backend;
pub mod cancellation;
pub mod compact;
mod compact_references;
pub mod compact_summarize;
pub mod config;
pub mod config_integration;
pub mod constants;
mod context_authority;
pub mod cost;
pub mod diagnostics;
pub mod event_store;
pub mod events;
pub mod file_state;
pub mod hooks;
pub mod max_tokens_escalation;
#[cfg(any(test, feature = "mock-core"))]
pub mod mock;
pub mod model_capabilities;
pub mod model_router;
pub mod permission;
pub mod permission_manager;
pub mod platform;
pub mod real_loop;
pub mod recovery;
pub mod state_machine;
pub mod storage;
mod streaming_executor;
pub mod token_budget;

// 新增模块
pub mod lazy_init;
pub mod memory_pool;
pub mod parallel_executor;
pub mod staged_compaction; // 分阶段压缩

#[cfg(feature = "exec-policy")]
pub mod execpolicy_integration;

pub use ask_user::{QuestionManager, UserAnswer, UserQuestion, ask_user_question};
pub use backend::{CoreBackend, CoreError, QueryStartRequest};
pub use cancellation::{
    AbortController, CancelReason, CancellationToken, QueryControl, create_abort_controller,
};
pub use compact::{
    CompactStrategy, ContextCompactor, compact_preservation_split, estimate_message_tokens,
    estimate_messages_tokens, reactive_compact,
};
pub use compact_summarize::{
    CompactSummarizeRuntime, ConfiguredCompactSummarizeRuntime, apply_model_compact_messages,
    format_messages_for_compact_prompt, request_compact_summary_text,
};
pub use config::{CoreConfigSnapshot, PermissionMode};
pub use cost::{CostTracker, ModelPricing, ModelUsage};
pub use diagnostics::{DiagnosticEvent, SecretRedactor};
pub use event_store::FileEventStore;
pub use events::{EventSink, MultiEventSink, NullEventSink, VecEventSink};
pub use file_state::{FileState, FileStateCache};
pub use hooks::{
    BlockingHook, HookContext, HookError, HookResult, HookType, LoggingHook, QueryHook, QueryHooks,
};
pub use max_tokens_escalation::MaxTokensEscalation;
#[cfg(any(test, feature = "mock-core"))]
pub use mock::MockCoreBackend;
pub use model_capabilities::{
    EXTENDED_CONTEXT_WINDOW, ModelCapabilities, STANDARD_CONTEXT_WINDOW, get_model_capabilities,
    get_model_context_window, is_legacy_model_id, parse_extended_context_suffix,
};
pub use model_router::{
    ModelRoute, ModelRouteDecision, ModelRoutePolicy, RouteSource, TaskClass, classify_task,
};
pub use permission::{PermissionDecision, PermissionGuard};
pub use permission_gate::{
    GuardianAuditResolver, GuardianAuditSandboxResolver, GuardianMode,
    InteractivePermissionResolver, InteractiveSandboxPermissionResolver, PermissionGate,
    PermissionMode as GatePermissionMode,
};
pub use permission_manager::{
    BashPermissionRule, PathOperation, PathPermissionRule,
    PermissionDecision as ManagedPermissionDecision, PermissionManager, PermissionStore,
    ToolPermissionRule,
};
pub use plan_mode::{Plan, PlanModeContext, PlanModeState, enter_plan_mode, exit_plan_mode};
pub use platform::{DisplayPath, TerminalProfile};
pub use real_loop::{
    PermissionResolver, RealCoreBackend, SandboxPermissionResolver, StaticPermissionResolver,
    StaticSandboxPermissionResolver,
};
pub use recovery::{RecoveryAction as RecoveryManagerAction, RecoveryManager};
pub use state_machine::{
    CompactDecision, QueryBudget, QueryPhase, QueryStateMachine, QueryTransitionInput,
    RecoveryAction, RecoveryPlan,
};
pub use storage::InMemoryEventStore;
pub use token_budget::{TokenBudgetDecision, TokenBudgetTracker};
pub use worktree::{Worktree, WorktreeError, WorktreeManager, WorktreeResult};

// 导出新增模块
#[cfg(feature = "exec-policy")]
pub use execpolicy_integration::{ExecPolicyGuard, PrebuiltPolicy};
pub use lazy_init::{LazyInitError, LazyInitManager, LazyInitStats, LazyLoader};
pub use memory_pool::{
    CacheConfig, CacheEntry, CacheStats, EvictionPolicy, ObjectPool, PoolStats, SmartCache,
    global_config_cache,
};
pub use parallel_executor::{
    ExecutionMode, ExecutionStats, PARALLELIZABLE_TOOLS, ParallelExecutor, ParallelExecutorConfig,
    ScopedExecutionError, ToolCallRequest, ToolExecutionResult, ToolExecutor,
    execute_scoped_owned_preserving_order, execute_scoped_preserving_order,
};
pub use poem_agent::{CompoundAIManager, ModelConfig, ModelUsageStats, WorkflowPhase};
#[cfg(feature = "exec-policy")]
pub use poem_execpolicy::{
    ExecDecision, NetworkProtocol, tokenize_command_line, tokenize_powershell_command_line,
};
pub use staged_compaction::{
    CompactionPreview, OptimizationLevel, PROTECTED_TOOL_TYPES, SLIDING_WINDOW_RECENT,
    SLIDING_WINDOW_THRESHOLD, STAGE_AGGRESSIVE, STAGE_COMPACT, STAGE_MASK, STAGE_PRUNE,
    STAGE_WARNING, StagedCompactor,
};
