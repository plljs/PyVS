//! Agent worker 执行器。
//!
//! 管理后台 agent worker 线程的生命周期，包括 spawn、cancel、await_completion。
//! 对齐 TS `runAsyncAgentLifecycle` 的后台执行模型。

use crate::agent::AgentId;
use crate::orchestrator::AgentOrchestrator;
use crate::tool_call_ledger::{ToolCallLedger, ToolOperationClaim};
use crate::worker::{
    AgentWorker, AgentWorkerConfig, AgentWorkerResult, OutputWriter, ToolExecutionOutput,
};
use poem_i18n::t_with_params;
use poem_protocol::ToolUse;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// 工具执行器 trait。
///
/// 将闭包抽象为 trait object，解决 `Fn(&ToolUse)` 生命周期问题。
pub trait ToolExecutor: Send + Sync {
    /// 执行工具调用。
    fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecutionOutput, String>;

    /// 返回跨 `ToolUseId` 的稳定业务操作声明。
    fn operation_claim(&self, _tool_use: &ToolUse) -> Result<Option<ToolOperationClaim>, String> {
        Ok(None)
    }
}

/// 为闭包类型实现 ToolExecutor。
impl<F> ToolExecutor for F
where
    F: for<'a> Fn(&'a ToolUse) -> Result<ToolExecutionOutput, String> + Send + Sync,
{
    fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecutionOutput, String> {
        self(tool_use)
    }
}

impl<T> ToolExecutor for Arc<T>
where
    T: ToolExecutor + ?Sized,
{
    fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecutionOutput, String> {
        (**self).execute(tool_use)
    }

    fn operation_claim(&self, tool_use: &ToolUse) -> Result<Option<ToolOperationClaim>, String> {
        (**self).operation_claim(tool_use)
    }
}

/// Agent 完成事件。
#[derive(Debug, Clone)]
pub struct AgentCompletionEvent {
    /// Agent ID。
    pub agent_id: AgentId,
    /// 执行结果。
    pub result: AgentWorkerResult,
}

/// Agent worker 执行器。
///
/// 负责在后台 tokio task 中执行 agent worker，并跟踪运行状态。
/// 支持取消、等待完成和轮询完成状态。
pub struct AgentWorkerExecutor {
    /// 运行中的 worker 任务句柄。
    running_workers: Arc<Mutex<BTreeMap<AgentId, tokio::task::JoinHandle<AgentWorkerResult>>>>,
    /// 每个运行中 Agent 对应的 Provider 取消令牌。
    cancellation_tokens: Arc<Mutex<BTreeMap<AgentId, poem_api::ApiCancellationToken>>>,
    /// 编排器引用。
    orchestrator: Arc<Mutex<AgentOrchestrator>>,
    /// 完成事件发送端。
    completion_sender: Option<mpsc::Sender<AgentCompletionEvent>>,
}

impl AgentWorkerExecutor {
    /// 创建执行器。
    pub fn new(orchestrator: Arc<Mutex<AgentOrchestrator>>) -> Self {
        Self {
            running_workers: Arc::new(Mutex::new(BTreeMap::new())),
            cancellation_tokens: Arc::new(Mutex::new(BTreeMap::new())),
            orchestrator,
            completion_sender: None,
        }
    }

    /// 设置完成事件通道。
    ///
    /// 当 agent 完成时，会通过该通道发送完成事件。
    pub fn with_completion_channel(mut self, sender: mpsc::Sender<AgentCompletionEvent>) -> Self {
        self.completion_sender = Some(sender);
        self
    }

    /// 在后台 spawn 一个 agent worker。
    ///
    /// `config` 是 worker 配置；`provider` 是模型 provider；
    /// `tool_executor` 是工具执行器；`output_writer` 是可选的输出写入器。
    ///
    /// 返回值表示 spawn 是否成功。失败时返回错误信息。
    pub fn spawn_worker<P>(
        &self,
        config: AgentWorkerConfig,
        provider: P,
        tool_executor: Arc<dyn ToolExecutor>,
        output_writer: Option<Arc<dyn OutputWriter>>,
    ) -> Result<(), String>
    where
        P: poem_api::ModelProvider + Send + Sync + 'static,
    {
        self.spawn_worker_with_ledger_root(config, provider, tool_executor, output_writer, None)
    }

    /// 按 Agent ID 注册并启动后台 worker。
    ///
    /// 同一 Agent ID 的并发启动会被拒绝；worker 完成后会发送事件并清理句柄与取消令牌。
    pub fn spawn_worker_with_ledger_root<P>(
        &self,
        config: AgentWorkerConfig,
        provider: P,
        tool_executor: Arc<dyn ToolExecutor>,
        output_writer: Option<Arc<dyn OutputWriter>>,
        ledger_root: Option<&Path>,
    ) -> Result<(), String>
    where
        P: poem_api::ModelProvider + Send + Sync + 'static,
    {
        let agent_id = config.agent_id.clone();
        let model = config.model.clone();

        // 创建 worker
        let mut worker = AgentWorker::new(
            agent_id.clone(),
            provider,
            model,
            tool_executor.clone(),
            self.orchestrator.clone(),
            config,
        );

        if let Some(root) = ledger_root {
            let path = root.join(format!("{}.json", agent_id.as_str()));
            let ledger = ToolCallLedger::load_or_new(path).map_err(|error| {
                t_with_params("agent.loadLedgerFailed", &[("error", &error.to_string())])
            })?;
            worker = worker.with_tool_call_ledger(Arc::new(ledger));
        }

        // 设置输出写入器
        if let Some(writer) = output_writer {
            worker = worker.with_output_writer(writer);
        }

        // 准备完成通知
        let completion_sender = self.completion_sender.clone();
        let running_workers = self.running_workers.clone();
        let cancellation_tokens = self.cancellation_tokens.clone();
        let worker_token = worker.cancellation_token();
        let agent_id_for_event = agent_id.clone();
        let agent_id_for_remove = agent_id.clone();
        let agent_id_for_map = agent_id.clone();

        let mut workers = self
            .running_workers
            .lock()
            .map_err(|_| "Agent worker registry lock is poisoned".to_string())?;
        if workers.contains_key(&agent_id_for_map) {
            return Err(format!(
                "Agent worker {} is already running",
                agent_id_for_map.as_str()
            ));
        }

        // 在持有 registry 锁时 spawn 并登记，避免并发启动相同 ID 覆盖 JoinHandle。
        let handle = tokio::spawn(async move {
            let result = worker.run();

            // 发送完成通知
            if let Some(sender) = completion_sender {
                let _ = sender
                    .send(AgentCompletionEvent {
                        agent_id: agent_id_for_event,
                        result: result.clone(),
                    })
                    .await;
            }

            // 从 running_workers 中移除
            if let Ok(mut workers) = running_workers.lock() {
                workers.remove(&agent_id_for_remove);
            }
            if let Ok(mut tokens) = cancellation_tokens.lock() {
                tokens.remove(&agent_id_for_remove);
            }

            result
        });

        workers.insert(agent_id_for_map.clone(), handle);
        self.cancellation_tokens
            .lock()
            .map_err(|_| "Agent cancellation registry lock is poisoned".to_string())?
            .insert(agent_id_for_map, worker_token);

        Ok(())
    }

    /// 检查指定 agent 是否正在运行。
    pub fn is_running(&self, agent_id: &AgentId) -> bool {
        if let Ok(workers) = self.running_workers.lock() {
            if let Some(handle) = workers.get(agent_id) {
                return !handle.is_finished();
            }
        }
        false
    }

    /// 取消 worker 的 provider 请求和编排器状态。
    ///
    /// 取消是协作式的：令牌立即发出信号，worker 在下一次循环边界退出。
    pub fn cancel(&self, agent_id: &AgentId) -> Result<(), String> {
        if let Ok(tokens) = self.cancellation_tokens.lock() {
            if let Some(token) = tokens.get(agent_id) {
                token.cancel();
            }
        }

        // 同步设置 orchestrator 中的取消状态
        if let Ok(mut orch) = self.orchestrator.lock() {
            let _ = orch.cancel(agent_id);
        }

        // 从 running_workers 中移除（如果已完成）
        if let Ok(mut workers) = self.running_workers.lock() {
            if let Some(handle) = workers.get(agent_id) {
                if handle.is_finished() {
                    workers.remove(agent_id);
                }
            }
        }

        Ok(())
    }

    /// 等待并消费指定 worker 的 JoinHandle。
    ///
    /// 找不到句柄或任务发生 Join 错误时返回 `None`；worker 自身的失败仍封装在结果中。
    pub async fn await_completion(&self, agent_id: &AgentId) -> Option<AgentWorkerResult> {
        let handle = {
            let Ok(mut workers) = self.running_workers.lock() else {
                return None;
            };
            workers.remove(agent_id)?
        };

        match handle.await {
            Ok(result) => Some(result),
            Err(_) => None,
        }
    }

    /// 清理已完成的句柄。
    ///
    /// 该接口刻意不读取 JoinHandle 结果；实际完成结果通过完成事件通道交付。
    #[must_use]
    pub fn poll_completed(&self) -> Vec<AgentCompletionEvent> {
        let mut to_remove = Vec::new();

        if let Ok(workers) = self.running_workers.lock() {
            for (agent_id, handle) in workers.iter() {
                if handle.is_finished() {
                    to_remove.push(agent_id.clone());
                }
            }
        }

        // 清理已完成的句柄
        if !to_remove.is_empty() {
            if let Ok(mut workers) = self.running_workers.lock() {
                for agent_id in &to_remove {
                    workers.remove(agent_id);
                }
            }
        }

        // 完成事件通过 completion channel 传递，这里只返回清理的 ID 列表
        // 调用方应使用 completion channel 接收实际结果
        Vec::new()
    }

    /// 获取运行中的 agent 数量。
    pub fn running_count(&self) -> usize {
        if let Ok(workers) = self.running_workers.lock() {
            workers.len()
        } else {
            0
        }
    }

    /// 获取所有运行中的 agent ID 列表。
    pub fn running_agents(&self) -> Vec<AgentId> {
        if let Ok(workers) = self.running_workers.lock() {
            workers.keys().cloned().collect()
        } else {
            Vec::new()
        }
    }
}

impl Default for AgentWorkerExecutor {
    fn default() -> Self {
        Self::new(Arc::new(Mutex::new(AgentOrchestrator::new())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AgentSpec, AgentStatus};
    use crate::worker::NullOutputWriter;
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
    use std::time::Duration;

    fn make_spec(id: &str) -> AgentSpec {
        AgentSpec {
            id: AgentId::new(id).unwrap(),
            role: "worker".to_string(),
            prompt: "test".to_string(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        }
    }

    /// Mock provider，立即返回 end_turn。
    struct QuickMockProvider;

    impl poem_api::ModelProvider for QuickMockProvider {
        fn name(&self) -> &'static str {
            "quick-mock"
        }

        fn stream_message(
            &self,
            _request: poem_api::ModelRequest,
        ) -> Result<poem_api::ModelStreamResponse, poem_api::ApiError> {
            Ok(poem_api::ModelStreamResponse {
                events: vec![
                    QueryEvent::Message {
                        message: Message::text(MessageRole::Assistant, "Done".to_string()),
                    },
                    QueryEvent::Finished {
                        session_id: SessionId::new("test").unwrap(),
                    },
                ],
                stop_reason: Some("end_turn".to_string()),
                usage: poem_api::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_tokens: 0,
                    cache_read_tokens: 0,
                },
            })
        }
    }

    /// 无操作工具执行器，用于测试。
    struct NoOpToolExecutor;

    impl ToolExecutor for NoOpToolExecutor {
        fn execute(&self, _tool_use: &ToolUse) -> Result<ToolExecutionOutput, String> {
            Err("no tools".to_string())
        }
    }

    #[tokio::test]
    async fn executor_spawns_and_tracks_worker() {
        let orchestrator = Arc::new(Mutex::new(AgentOrchestrator::new()));
        let agent_id = AgentId::new("spawn-test").unwrap();

        // 注册 agent
        {
            let mut orch = orchestrator.lock().unwrap();
            orch.fork(make_spec("spawn-test"), true).unwrap();
            orch.run(&agent_id, false, Duration::from_millis(1))
                .unwrap();
        }

        let executor = AgentWorkerExecutor::new(orchestrator.clone());

        let config = AgentWorkerConfig {
            agent_id: agent_id.clone(),
            model: "test".to_string(),
            initial_prompt: "test".to_string(),
            initial_messages: Vec::new(),
            system_prompt: None,
            max_runtime_secs: Some(5),
            max_message_rounds: Some(1),
            session_id: SessionId::new("test").unwrap(),
            tools: Vec::new(),
            mcp_tools: Vec::new(),
        };

        // 生成工作线程
        executor
            .spawn_worker(
                config,
                QuickMockProvider,
                Arc::new(NoOpToolExecutor),
                Some(Arc::new(NullOutputWriter)),
            )
            .unwrap();

        // 验证正在运行
        assert!(executor.is_running(&agent_id));
        assert_eq!(executor.running_count(), 1);

        // 等待完成
        let result = executor.await_completion(&agent_id).await;
        assert!(result.is_some());
        assert_eq!(result.unwrap().final_status, AgentStatus::Finished);

        // 验证不再运行
        assert!(!executor.is_running(&agent_id));
    }

    #[tokio::test]
    async fn executor_rejects_duplicate_agent_id_without_losing_original_handle() {
        let orchestrator = Arc::new(Mutex::new(AgentOrchestrator::new()));
        let agent_id = AgentId::new("duplicate-test").unwrap();
        {
            let mut orch = orchestrator.lock().unwrap();
            orch.fork(make_spec("duplicate-test"), true).unwrap();
            orch.run(&agent_id, false, Duration::from_millis(1))
                .unwrap();
        }
        let executor = AgentWorkerExecutor::new(orchestrator);
        let config = AgentWorkerConfig {
            agent_id: agent_id.clone(),
            model: "test".to_string(),
            initial_prompt: "test".to_string(),
            initial_messages: Vec::new(),
            system_prompt: None,
            max_runtime_secs: Some(5),
            max_message_rounds: Some(1),
            session_id: SessionId::new("duplicate-session").unwrap(),
            tools: Vec::new(),
            mcp_tools: Vec::new(),
        };

        executor
            .spawn_worker(
                config.clone(),
                QuickMockProvider,
                Arc::new(NoOpToolExecutor),
                None,
            )
            .unwrap();
        let error = executor
            .spawn_worker(config, QuickMockProvider, Arc::new(NoOpToolExecutor), None)
            .unwrap_err();

        assert!(error.contains("already running"));
        assert_eq!(executor.running_count(), 1);
        assert!(executor.await_completion(&agent_id).await.is_some());
    }

    #[tokio::test]
    async fn executor_cancels_worker() {
        let orchestrator = Arc::new(Mutex::new(AgentOrchestrator::new()));
        let agent_id = AgentId::new("cancel-test").unwrap();

        {
            let mut orch = orchestrator.lock().unwrap();
            orch.fork(make_spec("cancel-test"), true).unwrap();
            orch.run(&agent_id, false, Duration::from_millis(1))
                .unwrap();
        }

        let executor = AgentWorkerExecutor::new(orchestrator.clone());

        let config = AgentWorkerConfig {
            agent_id: agent_id.clone(),
            model: "test".to_string(),
            initial_prompt: "test".to_string(),
            initial_messages: Vec::new(),
            system_prompt: None,
            max_runtime_secs: Some(10),
            max_message_rounds: Some(100), // 多轮，让它有时间被取消
            session_id: SessionId::new("test").unwrap(),
            tools: Vec::new(),
            mcp_tools: Vec::new(),
        };

        executor
            .spawn_worker(
                config,
                QuickMockProvider,
                Arc::new(NoOpToolExecutor),
                Some(Arc::new(NullOutputWriter)),
            )
            .unwrap();

        // 取消
        executor.cancel(&agent_id).unwrap();

        // 等待完成
        let result = executor.await_completion(&agent_id).await;
        assert!(result.is_some());
        // Worker 应该在第一轮检测到取消并退出
        assert_eq!(result.unwrap().final_status, AgentStatus::Cancelled);
    }

    #[tokio::test]
    async fn executor_polls_completed_workers() {
        let orchestrator = Arc::new(Mutex::new(AgentOrchestrator::new()));
        let agent_id = AgentId::new("poll-test").unwrap();

        {
            let mut orch = orchestrator.lock().unwrap();
            orch.fork(make_spec("poll-test"), true).unwrap();
            orch.run(&agent_id, false, Duration::from_millis(1))
                .unwrap();
        }

        let executor = AgentWorkerExecutor::new(orchestrator.clone());

        let config = AgentWorkerConfig {
            agent_id: agent_id.clone(),
            model: "test".to_string(),
            initial_prompt: "test".to_string(),
            initial_messages: Vec::new(),
            system_prompt: None,
            max_runtime_secs: Some(5),
            max_message_rounds: Some(1),
            session_id: SessionId::new("test").unwrap(),
            tools: Vec::new(),
            mcp_tools: Vec::new(),
        };

        executor
            .spawn_worker(
                config,
                QuickMockProvider,
                Arc::new(NoOpToolExecutor),
                Some(Arc::new(NullOutputWriter)),
            )
            .unwrap();

        // 等待一小段时间让 worker 完成
        tokio::time::sleep(Duration::from_millis(100)).await;

        // 轮询完成（清理已完成的句柄）
        let _ = executor.poll_completed();
        // poll_completed 只清理句柄，不返回事件
        // 验证 worker 已不在运行列表中
        assert!(!executor.is_running(&agent_id));
    }

    #[tokio::test]
    async fn executor_sends_completion_event() {
        let orchestrator = Arc::new(Mutex::new(AgentOrchestrator::new()));
        let agent_id = AgentId::new("event-test").unwrap();

        {
            let mut orch = orchestrator.lock().unwrap();
            orch.fork(make_spec("event-test"), true).unwrap();
            orch.run(&agent_id, false, Duration::from_millis(1))
                .unwrap();
        }

        let (tx, mut rx) = mpsc::channel::<AgentCompletionEvent>(10);

        let executor = AgentWorkerExecutor::new(orchestrator.clone()).with_completion_channel(tx);

        let config = AgentWorkerConfig {
            agent_id: agent_id.clone(),
            model: "test".to_string(),
            initial_prompt: "test".to_string(),
            initial_messages: Vec::new(),
            system_prompt: None,
            max_runtime_secs: Some(5),
            max_message_rounds: Some(1),
            session_id: SessionId::new("test").unwrap(),
            tools: Vec::new(),
            mcp_tools: Vec::new(),
        };

        executor
            .spawn_worker(
                config,
                QuickMockProvider,
                Arc::new(NoOpToolExecutor),
                Some(Arc::new(NullOutputWriter)),
            )
            .unwrap();

        // 接收完成事件
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timeout")
            .expect("no event");

        assert_eq!(event.agent_id, agent_id);
        assert_eq!(event.result.final_status, AgentStatus::Finished);
    }
}
