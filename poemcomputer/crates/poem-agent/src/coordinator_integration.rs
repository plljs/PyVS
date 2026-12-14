//! Coordinator集成模块。
//!
//! 将Coordinator系统提示词和任务管理功能集成到查询执行流程。
//!
//! # 功能
//! - 系统提示词注入
//! - 任务通知处理
//! - Worker管理集成

use crate::coordinator::{
    Coordinator, CoordinatorConfig, CoordinatorRuntime, CoordinatorSnapshot,
    format_task_notification,
};
use serde_json::Value;
use std::sync::Arc;

/// Coordinator集成器。
///
/// 桥接Coordinator和查询执行流程。
pub struct CoordinatorIntegration {
    /// Coordinator实例。
    coordinator: Arc<Coordinator>,
    /// 集成模式。
    mode: CoordinatorIntegrationMode,
}

/// Coordinator集成模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorIntegrationMode {
    /// 不使用Coordinator。
    Disabled,
    /// 作为前置规划器（启动时注入系统提示词）。
    PrePlanner,
    /// 作为并发调度器（动态管理Worker）。
    ParallelScheduler,
    /// 作为监控器（接收任务通知）。
    Monitor,
}

/// Coordinator注入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorInjectionMode {
    /// 替换第一条system消息。
    ReplaceSystem,
    /// 追加到第一条system消息。
    AppendSystem,
    /// 作为user消息注入。
    InjectUser,
}

impl CoordinatorIntegration {
    /// 创建新的Coordinator集成器。
    pub fn new(coordinator: Arc<Coordinator>, mode: CoordinatorIntegrationMode) -> Self {
        Self { coordinator, mode }
    }

    /// 从配置创建。
    pub fn from_config(config: CoordinatorConfig) -> Self {
        let coordinator = Arc::new(Coordinator::new(config));
        Self::new(coordinator, CoordinatorIntegrationMode::PrePlanner)
    }

    /// 从配置和宿主执行运行时创建可实际调度 Worker 的集成器。
    pub fn from_config_with_runtime(
        config: CoordinatorConfig,
        runtime: Arc<dyn CoordinatorRuntime>,
    ) -> Self {
        let coordinator = Arc::new(Coordinator::with_runtime(config, runtime));
        Self::new(coordinator, CoordinatorIntegrationMode::PrePlanner)
    }

    /// 获取共享 Coordinator，供宿主的 Agent/SendMessage/TaskStop 工具调用同一状态机。
    pub fn coordinator(&self) -> Arc<Coordinator> {
        self.coordinator.clone()
    }

    /// 获取系统提示词。
    pub fn get_system_prompt(&self) -> String {
        self.coordinator.get_system_prompt()
    }

    /// 注入系统提示词到消息列表。
    pub fn inject_into_messages(&self, messages: &mut Vec<Value>, mode: CoordinatorInjectionMode) {
        if self.mode == CoordinatorIntegrationMode::Disabled {
            return;
        }

        let system_prompt = self.get_system_prompt();

        match mode {
            CoordinatorInjectionMode::ReplaceSystem => {
                // 替换第一条system消息；不存在时创建。
                if let Some(first) = messages.first_mut() {
                    if first.get("role").and_then(|r| r.as_str()) == Some("system") {
                        first["content"] = Value::String(system_prompt);
                    } else {
                        messages.insert(
                            0,
                            serde_json::json!({"role": "system", "content": system_prompt}),
                        );
                    }
                } else {
                    messages.push(serde_json::json!({"role": "system", "content": system_prompt}));
                }
            }
            CoordinatorInjectionMode::AppendSystem => {
                // 追加到第一条system消息
                if let Some(first) = messages.first_mut() {
                    if first.get("role").and_then(|r| r.as_str()) == Some("system") {
                        if let Some(content) = first.get_mut("content") {
                            if let Value::String(c) = content {
                                c.push_str("\n\n");
                                c.push_str(&system_prompt);
                            }
                        }
                    } else {
                        // 没有system消息，添加一条
                        messages.insert(
                            0,
                            Value::Object(serde_json::Map::from_iter([
                                ("role".to_string(), Value::String("system".to_string())),
                                ("content".to_string(), Value::String(system_prompt)),
                            ])),
                        );
                    }
                } else {
                    // 空消息列表，添加system消息
                    messages.push(Value::Object(serde_json::Map::from_iter([
                        ("role".to_string(), Value::String("system".to_string())),
                        ("content".to_string(), Value::String(system_prompt)),
                    ])));
                }
            }
            CoordinatorInjectionMode::InjectUser => {
                // 作为user消息注入
                messages.push(Value::Object(serde_json::Map::from_iter([
                    ("role".to_string(), Value::String("user".to_string())),
                    (
                        "content".to_string(),
                        Value::String(format!("[Coordinator System Prompt]\n\n{}", system_prompt,)),
                    ),
                ])));
            }
        }
    }

    /// 生成任务XML通知。
    pub fn generate_task_notification(
        &self,
        completion: &crate::coordinator::WorkerCompletionResult,
    ) -> String {
        format_task_notification(completion)
    }

    /// 创建Worker完成结果。
    pub fn create_completion_result(
        worker_id: &str,
        description: &str,
        status: crate::coordinator::WorkerCompletionStatus,
        result_text: Option<String>,
        usage: Option<TaskUsage>,
    ) -> crate::coordinator::WorkerCompletionResult {
        crate::coordinator::WorkerCompletionResult {
            worker_id: worker_id.to_string(),
            description: description.to_string(),
            status,
            result_text,
            usage: usage.map(|u| crate::coordinator::WorkerUsage {
                total_tokens: u.total_tokens,
                tool_uses: u.tool_uses as u64,
                duration_ms: u.duration_ms,
            }),
        }
    }

    /// 获取Coordinator状态快照。
    pub async fn get_snapshot(&self) -> CoordinatorSnapshot {
        self.coordinator.get_state_snapshot().await
    }

    /// 获取集成模式。
    pub fn mode(&self) -> CoordinatorIntegrationMode {
        self.mode
    }

    /// 设置集成模式。
    pub fn set_mode(&mut self, mode: CoordinatorIntegrationMode) {
        self.mode = mode;
    }
}

/// 任务使用统计。
#[derive(Debug, Clone, Copy)]
pub struct TaskUsage {
    /// 本次任务消耗的总令牌数。
    pub total_tokens: u64,
    /// 本次任务调用工具的次数。
    pub tool_uses: usize,
    /// 本次任务耗时（毫秒）。
    pub duration_ms: u64,
}

impl Default for CoordinatorIntegration {
    fn default() -> Self {
        Self::from_config(CoordinatorConfig::default())
    }
}

/// 查询引擎Coordinator集成。
///
/// 在查询开始时注入Coordinator系统提示词。
pub struct QueryEngineCoordinator {
    /// 集成器。
    integration: CoordinatorIntegration,
    /// 是否已注入。
    injected: bool,
}

impl QueryEngineCoordinator {
    /// 创建新的查询引擎Coordinator。
    pub fn new(config: CoordinatorConfig) -> Self {
        Self {
            integration: CoordinatorIntegration::from_config(config),
            injected: false,
        }
    }

    /// 准备查询消息。
    pub fn prepare_messages(&mut self, messages: &mut Vec<Value>) {
        if !self.injected {
            self.integration
                .inject_into_messages(messages, CoordinatorInjectionMode::AppendSystem);
            self.injected = true;
        }
    }

    /// 重置注入状态（用于新查询）。
    pub fn reset(&mut self) {
        self.injected = false;
    }

    /// 获取集成器引用。
    pub fn integration(&self) -> &CoordinatorIntegration {
        &self.integration
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinator_integration_new() {
        let config = CoordinatorConfig::default();
        let integration = CoordinatorIntegration::from_config(config);
        assert_eq!(integration.mode(), CoordinatorIntegrationMode::PrePlanner);
    }

    #[test]
    fn coordinator_get_system_prompt() {
        for simple_mode in [false, true] {
            let integration = CoordinatorIntegration::from_config(CoordinatorConfig {
                simple_mode,
                ..Default::default()
            });
            let prompt = integration.get_system_prompt();
            assert!(prompt.contains("coordinator"));
            assert!(prompt.contains("Worker"));
            assert!(prompt.contains("Preserve explicit user model and effort choices"));
            assert!(prompt.contains("opening tag alone does not establish provenance"));
            assert!(prompt.contains("current tool's recipient/task schema"));
            assert!(prompt.contains("user's scope and collaboration constraints"));
            assert!(prompt.contains("group related edits before focused checks"));
            assert!(!prompt.contains("Do not set the model parameter"));
            assert!(!prompt.contains("Parallelism is your superpower"));
            assert!(!prompt.contains("Workers have access to"));
            assert!(!prompt.contains("use subagent_type `worker`"));
            assert_eq!(
                prompt.contains("Simple mode requests a reduced worker tool set"),
                simple_mode
            );
            for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
                let bound = integration.coordinator().get_system_prompt_for_model(model);
                assert!(bound.ends_with(&prompt));
                assert_eq!(
                    bound.contains("system-prompt-coordinator-mode-orchestration.md"),
                    !model.starts_with("gpt")
                );
                assert_eq!(
                    bound
                        .matches("system-prompt-coordinator-cross-session-peer-guidance.md")
                        .count(),
                    1
                );
                assert_eq!(
                    bound.contains("gpt/codex-rs/core/templates/agents/orchestrator.md"),
                    model.starts_with("gpt")
                );
                assert!(bound.contains("Native coordinator peer boundary"));
                assert!(!bound.contains("WORKER_TOOL_ACCESS_NOTE"));
                assert!(!bound.contains("SYSTEM_NOTIFICATION_HEADER"));
                assert!(!bound.contains("spawn a fresh Agent"));
                assert!(!bound.contains("Stopped workers can be continued"));
                assert!(
                    crate::builtin_prompt_catalog::scenario(model, "coordinator_peers").is_empty()
                );
                assert!(crate::builtin_prompt_catalog::scenario(model, "coordinator").is_empty());
            }
        }
    }

    #[test]
    fn coordinator_inject_append_system() {
        let integration = CoordinatorIntegration::default();
        let mut messages = vec![serde_json::json!({
            "role": "system",
            "content": "Original system prompt"
        })];

        integration.inject_into_messages(&mut messages, CoordinatorInjectionMode::AppendSystem);

        let content = messages[0]["content"].as_str().unwrap();
        assert!(content.contains("Original system prompt"));
        assert!(content.contains("coordinator"));
    }

    #[test]
    fn coordinator_inject_to_empty_messages() {
        let integration = CoordinatorIntegration::default();
        let mut messages = vec![];

        integration.inject_into_messages(&mut messages, CoordinatorInjectionMode::AppendSystem);

        assert!(!messages.is_empty());
        assert_eq!(messages[0]["role"], "system");
    }

    #[test]
    fn coordinator_replace_system_replaces_instead_of_appending() {
        let integration = CoordinatorIntegration::default();
        let mut messages = vec![serde_json::json!({
            "role": "system",
            "content": "Original system prompt"
        })];

        integration.inject_into_messages(&mut messages, CoordinatorInjectionMode::ReplaceSystem);

        let content = messages[0]["content"].as_str().unwrap();
        assert!(!content.contains("Original system prompt"));
        assert!(content.contains("coordinator"));
    }

    #[test]
    fn coordinator_replace_system_inserts_when_missing() {
        let integration = CoordinatorIntegration::default();
        let mut messages = vec![serde_json::json!({"role": "user", "content": "Hello"})];

        integration.inject_into_messages(&mut messages, CoordinatorInjectionMode::ReplaceSystem);

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["role"], "user");
    }

    #[test]
    fn coordinator_disabled_mode() {
        let config = CoordinatorConfig::default();
        let integration = CoordinatorIntegration::new(
            Arc::new(Coordinator::new(config)),
            CoordinatorIntegrationMode::Disabled,
        );

        let mut messages = vec![serde_json::json!({
            "role": "system",
            "content": "Original"
        })];

        integration.inject_into_messages(&mut messages, CoordinatorInjectionMode::AppendSystem);

        // Disabled模式不应该修改消息
        let content = messages[0]["content"].as_str().unwrap();
        assert_eq!(content, "Original");
    }

    #[test]
    fn query_engine_coordinator_prepare() {
        let mut query_coord = QueryEngineCoordinator::new(CoordinatorConfig::default());
        let mut messages = vec![serde_json::json!({
            "role": "user",
            "content": "Hello"
        })];

        query_coord.prepare_messages(&mut messages);

        // 应该添加了system消息
        assert!(messages.len() >= 2);
    }

    #[test]
    fn query_engine_coordinator_reset() {
        let mut query_coord = QueryEngineCoordinator::new(CoordinatorConfig::default());
        assert!(!query_coord.injected);

        let mut messages = vec![];
        query_coord.prepare_messages(&mut messages);
        assert!(query_coord.injected);

        query_coord.reset();
        assert!(!query_coord.injected);
    }
}
