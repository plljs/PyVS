//! Subagent 管理器实现。
//!
//! 学习 OpenDev 设计，提供完整的 Subagent 注册、生命周期管理和执行策略。
//!
//! # 核心特性
//! - SubAgentSpec 规范定义（支持工具限制、权限规则、模型覆盖）
//! - 内置 Subagent 类型（Explore、Planner、General、Build、Verification）
//! - SubagentRunner trait（SimpleReactRunner、StandardReactRunner）
//! - 死循环检测与恢复
//! - 工具模式延迟加载（ToolSearch 模式）
//! - 并行执行引擎

pub mod doom_loop;
pub mod manager;
pub mod parallel;
pub mod provider_adapter;
pub mod runner;
pub mod spec;
pub mod task_manager;

pub use doom_loop::{DoomLoopAction, DoomLoopDetector, RecoveryAction};
pub use manager::SubagentManager;
pub use parallel::{ParallelExecutor, ParallelPolicy};
#[cfg(test)]
pub use provider_adapter::MockLlmProvider;
pub use provider_adapter::ThreadSafeProvider;
pub use runner::{RunnerContext, SimpleReactRunner, StandardReactRunner, SubagentRunner};
pub use spec::{
    AgentMode, AgentPermissionMode, IsolationMode, PermissionAction, PermissionRule, SubAgentSpec,
    SubagentType,
};
pub use task_manager::{TaskInfo, TaskManager, TaskState};
