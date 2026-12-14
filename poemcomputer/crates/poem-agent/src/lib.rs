//! PoemAI 多 Agent 编排。
//!
//! 本 crate 重建 subagent、fork、background、team 和 swarm 的核心边界，
//! 包括消息传递、能力管理、生命周期事件和团队协调。
//!
//! # 核心特性
//! - Subagent 管理器（学习 OpenDev 设计）
//! - 死循环检测与恢复
//! - 并行执行引擎
//! - 任务管理器
//! - 工具模式延迟加载
//! - 团队管理器（新增）
//! - 复合式 AI 支持（新增）
//! - 协调器集成（新增）

#![cfg_attr(test, allow(deprecated))]

#[cfg(test)]
mod integration_tests;

pub mod agent;
pub mod builtin_prompt_catalog;
pub mod builtin_prompts;
pub mod communication;
pub mod control_plane;
pub mod coordinator;
pub mod coordinator_integration;
pub mod definition;
pub mod durable_control_plane;
pub mod error;
pub mod executor;
/// 旧版 Mailbox 通信系统（已废弃）。
///
/// 功能已合并到 [`communication`] 模块（含 Pub/Sub 超集）。
/// 此模块保留仅为向后兼容；新代码应使用 `communication::UnifiedAgentMessage` 等。
#[deprecated(since = "2.5.0", note = "使用 communication 模块替代；mailbox 已合并")]
pub mod mailbox;
pub mod mcp_initialization;
pub mod memory;
pub mod orchestrator;
pub mod progress;
pub mod resume;
pub mod retry;
pub mod skill_preload;
pub mod subagents;
pub mod summary;
pub mod supervisor;
pub mod tool_call_ledger;
pub mod worker;

// 新增模块
pub mod compound_worker;
pub mod parallel_coordinator;
pub mod team_task_manager;

pub use agent::{
    AgentBudgetReservation, AgentCapability, AgentId, AgentLifecycleEvent, AgentLifecycleEventPage,
    AgentMailboxSnapshot, AgentMessage, AgentSpec, AgentStatus, CommunicationProtocol, MessageType,
    PendingAgentMessageDelivery, PendingAgentMessageInput, PendingAgentMessageRecord,
    PendingAgentMessageStatus,
};
pub use control_plane::{
    AgentBudget, AgentControlPlane, AgentControlSnapshot, ControlAgentState, ControlMessage,
};
pub use coordinator::{
    AGENT_TOOL_NAME, COORDINATOR_MODE_ENV, Coordinator, CoordinatorConfig, CoordinatorError,
    CoordinatorLaunchRequest, CoordinatorRuntime, CoordinatorRuntimeLaunch, CoordinatorSnapshot,
    CoordinatorState, INTERNAL_WORKER_TOOLS, McpClientInfo, SEND_MESSAGE_TOOL_NAME,
    SIMPLE_MODE_WORKER_TOOLS, TASK_STOP_TOOL_NAME, WorkerCompletionResult, WorkerCompletionStatus,
    WorkerContextOptions, WorkerInfo, WorkerLaunchResult, WorkerStatus, WorkerUsage,
    format_task_notification, get_coordinator_user_context, is_coordinator_mode, is_simple_mode,
    match_session_mode, parse_task_notification,
};
pub use definition::{
    AgentDefinition, AgentDefinitionParseOptions, AgentDefinitionSource, AgentEffort,
    AgentParseFailure, AgentParseFailureKind, ResolvedAgentDefinition,
    parse_agent_definition_from_json, parse_agent_definition_from_markdown,
    parse_plugin_agent_definition_from_markdown, resolve_active_agent_definitions,
    resolve_agent_overrides_for_display, sort_agents_by_display_name,
};
pub use durable_control_plane::{
    AgentBudgetAvailability, AgentMailboxSubscription, BudgetReconcileOutcome,
    DurableAgentControlPlane,
};
pub use error::AgentError;
pub use executor::{AgentCompletionEvent, AgentWorkerExecutor, ToolExecutor};
pub use memory::{AgentMemory, AgentMemorySnapshot, MemoryEntry, MemoryMergeReport, MemoryScope};
mod channel_archive_recovery;
pub use orchestrator::{
    AgentChannelArchivePost, AgentChannelMetadata, AgentChannelPostDelivery,
    AgentChannelSubscriptions, AgentOrchestrator, AgentOrchestratorSnapshot, AgentTeamSnapshot,
    channel_recipient_message_id,
};
pub use progress::{AgentProgress, AgentUsage, ProgressTracker, ToolActivity};
pub use resume::{
    ContentReplacementRecord, ContentReplacementState, ResumePromptMessages,
    ResumedWorktreeDecision, ResumedWorktreeFallback, filter_orphaned_thinking_only_messages,
    filter_unresolved_tool_uses, filter_whitespace_only_assistant_messages,
    prepare_resume_prompt_messages, reconstruct_content_replacement_state,
    reconstruct_for_subagent_resume, resolve_resumed_worktree_path,
};
pub use retry::{
    RetryConfig, RetryConfigBuilder, RetryExecutor, RetryResult, RetryStats, RetryableErrorType,
};
pub use summary::{
    AgentSummary, LLMSummarizer, LLMSummarizerConfig, SummaryFormat, SummaryProvider, TeamStats,
    compute_team_stats,
};
pub use supervisor::{DurableAgentSupervisor, SupervisorCommit};
pub use tool_call_ledger::{
    DuplicateOperationBehavior, ToolCallLedger, ToolCallLedgerError, ToolCallOutcome,
    ToolCallStart, ToolCallState, ToolOperationClaim,
};
pub use worker::{
    AgentWorker, AgentWorkerConfig, AgentWorkerResult, DiskOutputWriter, NullOutputWriter,
    OutputWriter, ProgressCallback, ToolExecutionOutput, WorkerProgressEvent,
};

// Subagent 模块导出
pub use subagents::{
    doom_loop::{DoomLoopAction, DoomLoopDetector, RecoveryAction},
    manager::SubagentManager,
    parallel::{PARALLELIZABLE_TOOLS, ParallelExecutor, ParallelPolicy},
    runner::{
        RunnerContext, SimpleReactRunner, StandardReactRunner, SubagentRunner, select_runner,
    },
    spec::{
        AgentMode, AgentPermissionMode, IsolationMode, PermissionAction, PermissionRule,
        SubAgentSpec, SubagentType, code_explorer_spec, general_spec, planner_spec,
        project_init_spec, verification_spec,
    },
    task_manager::{TaskInfo, TaskManager, TaskState},
};

// 新增：团队管理器和任务管理器导出
pub use team_task_manager::{
    AgentConfig, AgentType, ParallelStrategy, PermissionMode as TeamPermissionMode, TaskEvent,
    TaskId, TaskInfo as BackgroundTaskInfo, TaskManager as BackgroundTaskManager, TaskManagerError,
    TaskPriority, TaskResult, TaskState as BackgroundTaskState, Team, TeamId, TeamManager,
    TeamManagerError, WorkflowDefinition, WorkflowStep,
};

// 新增：复合式 AI 集成的 Agent Worker 导出
pub use compound_worker::{
    CompoundAIManager, CompoundAgentWorkerConfig, ModelConfig, ModelPricing, ModelUsage,
    ModelUsageStats, ThinkingContext, WorkflowPhase, default_pricing,
};

// 新增：并行执行器集成的协调器导出
pub use parallel_coordinator::{
    CoordinatorToolExecutorAdapter, ExecutionMode, ExecutionStats,
    PARALLELIZABLE_TOOLS as COORD_PARALLELIZABLE_TOOLS, ParallelCoordinator,
    ParallelExecutorConfig, ToolCallRequest, ToolExecutionResult,
};

// 新增：协调器集成导出
pub use coordinator_integration::{
    CoordinatorInjectionMode, CoordinatorIntegration, CoordinatorIntegrationMode,
    QueryEngineCoordinator, TaskUsage,
};
