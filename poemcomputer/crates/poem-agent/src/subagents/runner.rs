//! SubagentRunner trait 和实现。
//!
//! 提供真实的 ReAct 循环执行，支持：
//! - 真实 LLM provider 调用
//! - 工具执行（并行批量只读工具）
//! - Doom loop 检测
//! - 超时管理

use crate::subagents::doom_loop::{DoomLoopAction, DoomLoopDetector, RecoveryAction};
use crate::subagents::spec::{SubAgentSpec, SubagentType};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Agent 执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentResult {
    /// 是否成功。
    pub success: bool,
    /// 最终消息列表。
    pub messages: Vec<serde_json::Value>,
    /// 错误消息（可选）。
    pub error: Option<String>,
    /// 总工具调用次数。
    pub tool_call_count: usize,
    /// 输入 Token 数。
    pub input_tokens: u64,
    /// 输出 Token 数。
    pub output_tokens: u64,
}

impl AgentResult {
    /// 创建成功结果。
    pub fn success(messages: Vec<serde_json::Value>) -> Self {
        Self {
            success: true,
            messages,
            error: None,
            tool_call_count: 0,
            input_tokens: 0,
            output_tokens: 0,
        }
    }

    /// 创建失败结果。
    pub fn fail(error: String, messages: Vec<serde_json::Value>) -> Self {
        Self {
            success: false,
            messages,
            error: Some(error),
            tool_call_count: 0,
            input_tokens: 0,
            output_tokens: 0,
        }
    }

    /// 创建超时结果。
    pub fn timeout(messages: Vec<serde_json::Value>, tokens: TokenUsage) -> Self {
        Self {
            success: false,
            messages,
            error: Some("Execution timeout".to_string()),
            tool_call_count: 0,
            input_tokens: tokens.input,
            output_tokens: tokens.output,
        }
    }

    /// 创建最大迭代结果。
    pub fn max_iterations(messages: Vec<serde_json::Value>, tokens: TokenUsage) -> Self {
        Self {
            success: true,
            messages,
            error: Some("Reached max iterations".to_string()),
            tool_call_count: 0,
            input_tokens: tokens.input,
            output_tokens: tokens.output,
        }
    }

    /// 合并统计。
    pub fn merge_stats(&mut self, other: &AgentResult) {
        self.tool_call_count += other.tool_call_count;
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
    }
}

/// Token 使用统计。
#[derive(Debug, Clone, Default)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
}

impl TokenUsage {
    pub fn new(input: u64, output: u64) -> Self {
        Self { input, output }
    }
}

impl std::ops::AddAssign for TokenUsage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
    }
}

/// 工具执行器 trait。
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    /// 执行工具。
    async fn execute(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ToolError>;

    /// 批量执行工具（并行）。
    async fn execute_batch(
        &self,
        tools: Vec<(String, serde_json::Value)>,
    ) -> Vec<Result<serde_json::Value, ToolError>> {
        let mut results = Vec::with_capacity(tools.len());
        for (name, args) in tools {
            results.push(self.execute(&name, &args).await);
        }
        results
    }
}

/// 工具错误类型。
#[derive(Debug, Clone)]
pub enum ToolError {
    /// 工具不存在。
    NotFound(String),
    /// 权限拒绝。
    PermissionDenied(String),
    /// 参数错误。
    InvalidArguments(String),
    /// 执行超时。
    Timeout,
    /// 执行错误。
    ExecutionError(String),
    /// 取消。
    Cancelled,
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::NotFound(name) => write!(f, "[{code}] Tool not found: {}", name),
            Self::PermissionDenied(msg) => write!(f, "[{code}] Permission denied: {}", msg),
            Self::InvalidArguments(msg) => write!(f, "[{code}] Invalid arguments: {}", msg),
            Self::Timeout => write!(f, "[{code}] Tool execution timeout"),
            Self::ExecutionError(msg) => write!(f, "[{code}] Execution error: {}", msg),
            Self::Cancelled => write!(f, "[{code}] Tool execution cancelled"),
        }
    }
}

impl ToolError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-agent subagent tool 子范围 0xP000C161–0xP000C166。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "0xP000C161",
            Self::PermissionDenied(_) => "0xP000C162",
            Self::InvalidArguments(_) => "0xP000C163",
            Self::Timeout => "0xP000C164",
            Self::ExecutionError(_) => "0xP000C165",
            Self::Cancelled => "0xP000C166",
        }
    }
}

impl std::error::Error for ToolError {}

/// LLM Provider trait。
#[async_trait]
pub trait LlmProvider: Send + Sync {
    /// 发送消息并获取响应。
    async fn complete(
        &self,
        messages: &[serde_json::Value],
        tools: Option<&[serde_json::Value]>,
    ) -> Result<LlmResponse, LlmError>;
}

/// LLM 响应。
#[derive(Debug, Clone)]
pub struct LlmResponse {
    /// 响应内容。
    pub content: String,
    /// 工具调用列表。
    pub tool_calls: Vec<ToolCall>,
    /// Token 使用。
    pub usage: TokenUsage,
    /// 是否结束轮次。
    pub stop_reason: StopReason,
}

/// 工具调用。
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

/// 停止原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
}

/// LLM 错误。
#[derive(Debug, Clone)]
pub enum LlmError {
    ApiError(String),
    RateLimited,
    Timeout,
    InvalidResponse(String),
    Cancelled,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::ApiError(msg) => write!(f, "[{code}] API error: {}", msg),
            Self::RateLimited => write!(f, "[{code}] Rate limited"),
            Self::Timeout => write!(f, "[{code}] Request timeout"),
            Self::InvalidResponse(msg) => write!(f, "[{code}] Invalid response: {}", msg),
            Self::Cancelled => write!(f, "[{code}] Request cancelled"),
        }
    }
}

impl LlmError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-agent subagent LLM 子范围 0xP000C171–0xP000C175。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::ApiError(_) => "0xP000C171",
            Self::RateLimited => "0xP000C172",
            Self::Timeout => "0xP000C173",
            Self::InvalidResponse(_) => "0xP000C174",
            Self::Cancelled => "0xP000C175",
        }
    }
}

impl std::error::Error for LlmError {}

/// Runner 上下文。
pub struct RunnerContext {
    /// 最大迭代数。
    pub max_iterations: usize,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
    /// 启用 doom loop 检测。
    pub enable_doom_loop_detection: bool,
    /// 启用工具延迟加载。
    pub enable_tool_deferral: bool,
    /// 核心工具列表。
    pub core_tools: HashSet<String>,
    /// 已激活的工具列表。
    pub activated_tools: HashSet<String>,
    /// LLM Provider。
    pub provider: Option<Arc<dyn LlmProvider>>,
    /// 工具执行器。
    pub tool_executor: Option<Arc<dyn ToolExecutor>>,
    /// 可用工具定义。
    pub tools: Vec<serde_json::Value>,
    /// 取消标志。
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Default for RunnerContext {
    fn default() -> Self {
        Self {
            max_iterations: 25,
            timeout_secs: 300,
            enable_doom_loop_detection: true,
            enable_tool_deferral: false,
            core_tools: HashSet::new(),
            activated_tools: HashSet::new(),
            provider: None,
            tool_executor: None,
            tools: Vec::new(),
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

impl RunnerContext {
    /// 检查是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// 循环状态。
#[derive(Debug)]
pub struct LoopState {
    pub iteration: usize,
    pub tool_calls: Vec<ToolCall>,
    pub total_usage: TokenUsage,
    pub started_at: Instant,
    pub last_tool_calls: Vec<String>,
}

impl LoopState {
    pub fn new() -> Self {
        Self {
            iteration: 0,
            tool_calls: Vec::new(),
            total_usage: TokenUsage::default(),
            started_at: Instant::now(),
            last_tool_calls: Vec::new(),
        }
    }

    pub fn record_iteration(&mut self, tool_calls: Vec<ToolCall>, usage: TokenUsage) {
        self.iteration += 1;
        self.last_tool_calls = tool_calls.iter().map(|t| t.name.clone()).collect();
        self.tool_calls.extend(tool_calls);
        self.total_usage += usage;
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }
}

impl Default for LoopState {
    fn default() -> Self {
        Self::new()
    }
}

/// SubagentRunner trait。
#[async_trait]
pub trait SubagentRunner: Send + Sync {
    /// 执行 subagent。
    async fn run(
        &mut self,
        ctx: &mut RunnerContext,
        messages: &mut Vec<serde_json::Value>,
    ) -> Result<AgentResult, crate::AgentError>;

    /// Runner 名称。
    fn name(&self) -> &str;
}

/// 简单 ReAct Runner。
///
/// 用于 Explore 等 subagent，特点：
/// - 最小化循环（无 thinking/critique）
/// - 无 doom loop 检测
/// - 高迭代上限（100）
pub struct SimpleReactRunner {
    /// 最大迭代数。
    max_iterations: usize,
    /// 最大执行时间。
    max_duration: Duration,
}

impl SimpleReactRunner {
    /// 创建新的 runner。
    pub fn new(max_iterations: usize, max_duration: Duration) -> Self {
        Self {
            max_iterations,
            max_duration,
        }
    }

    /// 从 SubagentType 创建默认配置。
    pub fn from_type(subagent_type: SubagentType) -> Self {
        Self::new(
            subagent_type.default_max_steps() as usize,
            Duration::from_secs(600),
        )
    }
}

#[async_trait]
impl SubagentRunner for SimpleReactRunner {
    async fn run(
        &mut self,
        ctx: &mut RunnerContext,
        messages: &mut Vec<serde_json::Value>,
    ) -> Result<AgentResult, crate::AgentError> {
        let mut state = LoopState::new();
        let provider = ctx
            .provider
            .as_ref()
            .ok_or_else(|| crate::AgentError::InvalidInput {
                reason: "No LLM provider configured".to_string(),
            })?;

        loop {
            // ReAct 每一轮都先检查取消信号，避免停止后的任务继续请求模型或执行工具。
            // 1. 检查取消
            if ctx.is_cancelled() {
                return Ok(AgentResult::fail("Cancelled".to_string(), messages.clone()));
            }

            // 超时检查位于每轮入口，覆盖模型调用和工具调用之间的循环推进。
            // 2. 检查超时
            if state.elapsed() > self.max_duration {
                return Ok(AgentResult::timeout(messages.clone(), state.total_usage));
            }

            // 迭代上限是最后一道循环护栏，防止模型持续产生工具调用。
            // 3. 检查最大迭代
            if state.iteration >= self.max_iterations {
                return Ok(AgentResult::max_iterations(
                    messages.clone(),
                    state.total_usage,
                ));
            }

            // 将工具定义随请求发送；没有工具时传 None，让 provider 使用纯文本响应模式。
            // 4. 调用 LLM
            let tools = if ctx.tools.is_empty() {
                None
            } else {
                Some(&ctx.tools[..])
            };
            let response = provider.complete(messages, tools).await.map_err(|e| {
                crate::AgentError::ExecutionFailed {
                    reason: e.to_string(),
                }
            })?;

            // 累加每次模型响应的 token，超时、上限和最终结果都会复用该统计。
            // 5. 记录使用量
            state.total_usage += response.usage.clone();

            // 先保留 assistant 响应，再决定是结束本轮还是把工具结果接回上下文。
            // 6. 添加 assistant 消息
            messages.push(serde_json::json!({
                "role": "assistant",
                "content": response.content,
            }));

            // EndTurn 或没有工具调用表示 ReAct 已得到最终答复，无需再开启下一轮。
            // 7. 检查是否结束
            if response.stop_reason == StopReason::EndTurn || response.tool_calls.is_empty() {
                return Ok(AgentResult {
                    success: true,
                    messages: messages.clone(),
                    error: None,
                    tool_call_count: state.tool_calls.len(),
                    input_tokens: state.total_usage.input,
                    output_tokens: state.total_usage.output,
                });
            }

            // 工具调用必须逐一执行，并将成功值或结构化错误都写回下一轮消息。
            // 8. 执行工具
            if let Some(executor) = &ctx.tool_executor {
                for tool_call in &response.tool_calls {
                    let result = executor
                        .execute(&tool_call.name, &tool_call.arguments)
                        .await;

                    let result_content = match result {
                        Ok(value) => value.to_string(),
                        Err(e) => format!("Error: {}", e),
                    };

                    messages.push(serde_json::json!({
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": tool_call.id,
                            "content": result_content,
                        }],
                    }));
                }
            }

            // 记录本轮工具调用和响应用量，下一轮入口据此判断迭代上限与总消耗。
            // 9. 记录迭代
            state.record_iteration(response.tool_calls, response.usage);
        }
    }

    fn name(&self) -> &str {
        "SimpleReactRunner"
    }
}

/// 标准 ReAct Runner 配置。
#[derive(Debug, Clone)]
pub struct ReactLoopConfig {
    /// 最大迭代数。
    pub max_iterations: Option<usize>,
    /// 最大提示尝试数。
    pub max_nudge_attempts: usize,
    /// 最大 todo 提示数。
    pub max_todo_nudges: usize,
    /// 启用 thinking。
    pub enable_thinking: bool,
    /// 启用 critique。
    pub enable_critique: bool,
    /// 启用 doom loop 检测。
    pub enable_doom_loop_detection: bool,
    /// 启用 proactive reminders。
    pub enable_proactive_reminders: bool,
}

impl Default for ReactLoopConfig {
    fn default() -> Self {
        Self {
            max_iterations: Some(25),
            max_nudge_attempts: 3,
            max_todo_nudges: 2,
            enable_thinking: true,
            enable_critique: false,
            enable_doom_loop_detection: true,
            enable_proactive_reminders: true,
        }
    }
}

/// 标准 ReAct Runner。
///
/// 用于通用 subagent，特点：
/// - 完整 ReAct 循环
/// - Doom loop 检测
/// - Thinking/critique（可选）
pub struct StandardReactRunner {
    /// 配置。
    config: ReactLoopConfig,
    /// Doom loop 检测器。
    doom_detector: DoomLoopDetector,
}

impl StandardReactRunner {
    /// 创建新的 runner。
    pub fn new(config: ReactLoopConfig) -> Self {
        Self {
            config,
            doom_detector: DoomLoopDetector::new(),
        }
    }

    /// 从 SubAgentSpec 创建。
    pub fn from_spec(spec: &SubAgentSpec) -> Self {
        let max_iterations = spec.max_steps.map(|s| s as usize);
        Self::new(ReactLoopConfig {
            max_iterations,
            ..Default::default()
        })
    }

    /// 检查 doom loop。
    fn check_doom_loop(&mut self, tool_calls: &[ToolCall]) -> (DoomLoopAction, String) {
        if !self.config.enable_doom_loop_detection {
            return (DoomLoopAction::None, String::new());
        }

        let tool_call_values: Vec<serde_json::Value> = tool_calls
            .iter()
            .map(|t| {
                serde_json::json!({
                    "name": t.name,
                    "arguments": t.arguments,
                })
            })
            .collect();

        self.doom_detector.check(&tool_call_values)
    }

    /// 注入恢复消息。
    fn inject_recovery_message(messages: &mut Vec<serde_json::Value>, recovery: RecoveryAction) {
        let content = match recovery {
            RecoveryAction::Nudge(msg) => msg,
            RecoveryAction::StepBack(msg) => format!("Step back: {}", msg),
            RecoveryAction::CompactContext => {
                "Consider compacting context to break the loop.".to_string()
            }
        };

        messages.push(serde_json::json!({
            "role": "user",
            "content": format!("[System]: {}", content)
        }));
    }
}

#[async_trait]
impl SubagentRunner for StandardReactRunner {
    async fn run(
        &mut self,
        ctx: &mut RunnerContext,
        messages: &mut Vec<serde_json::Value>,
    ) -> Result<AgentResult, crate::AgentError> {
        let max_iterations = self.config.max_iterations.unwrap_or(ctx.max_iterations);
        let mut state = LoopState::new();

        let provider = ctx
            .provider
            .as_ref()
            .ok_or_else(|| crate::AgentError::InvalidInput {
                reason: "No LLM provider configured".to_string(),
            })?;

        loop {
            // ReAct 每一轮都先检查取消信号，避免停止后的任务继续请求模型或执行工具。
            // 1. 检查取消
            if ctx.is_cancelled() {
                return Ok(AgentResult::fail("Cancelled".to_string(), messages.clone()));
            }

            // 2. 检查超时
            if state.elapsed() > Duration::from_secs(ctx.timeout_secs) {
                return Ok(AgentResult::timeout(messages.clone(), state.total_usage));
            }

            // 3. 检查最大迭代
            if state.iteration >= max_iterations {
                return Ok(AgentResult::max_iterations(
                    messages.clone(),
                    state.total_usage,
                ));
            }

            // 将工具定义随请求发送；没有工具时传 None，让 provider 使用纯文本响应模式。
            // 4. 调用 LLM
            let tools = if ctx.tools.is_empty() {
                None
            } else {
                Some(&ctx.tools[..])
            };
            let response = provider.complete(messages, tools).await.map_err(|e| {
                crate::AgentError::ExecutionFailed {
                    reason: e.to_string(),
                }
            })?;

            // 累加每次模型响应的 token，超时、上限和最终结果都会复用该统计。
            // 5. 记录使用量
            state.total_usage += response.usage.clone();

            // 先保留 assistant 响应，再决定是结束本轮还是把工具结果接回上下文。
            // 6. 添加 assistant 消息
            messages.push(serde_json::json!({
                "role": "assistant",
                "content": response.content,
            }));

            // EndTurn 或没有工具调用表示 ReAct 已得到最终答复，无需再开启下一轮。
            // 7. 检查是否结束
            if response.stop_reason == StopReason::EndTurn || response.tool_calls.is_empty() {
                return Ok(AgentResult {
                    success: true,
                    messages: messages.clone(),
                    error: None,
                    tool_call_count: state.tool_calls.len(),
                    input_tokens: state.total_usage.input,
                    output_tokens: state.total_usage.output,
                });
            }

            // Doom loop 先于工具执行检查；重定向/通知会注入恢复提示，强制停止直接结束任务。
            // 8. Doom loop 检测
            let (action, _reason) = self.check_doom_loop(&response.tool_calls);
            match action {
                DoomLoopAction::ForceStop => {
                    // 检测器升级为强制停止时，不再执行当前批次工具，避免循环继续扩大。
                    return Ok(AgentResult::fail(
                        "Doom loop detected - stopping execution".to_string(),
                        messages.clone(),
                    ));
                }
                DoomLoopAction::Redirect | DoomLoopAction::Notify => {
                    // Redirect/Notify 通过恢复动作改变下一轮提示，给模型机会脱离重复路径。
                    let recovery = self.doom_detector.recovery_action(&action);
                    Self::inject_recovery_message(messages, recovery);
                }
                DoomLoopAction::None => {}
            }

            // 9. 执行工具
            if let Some(executor) = &ctx.tool_executor {
                for tool_call in &response.tool_calls {
                    let result = executor
                        .execute(&tool_call.name, &tool_call.arguments)
                        .await;

                    let result_content = match result {
                        Ok(value) => value.to_string(),
                        Err(e) => format!("Error: {}", e),
                    };

                    messages.push(serde_json::json!({
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": tool_call.id,
                            "content": result_content,
                        }],
                    }));
                }
            }

            // 10. 记录迭代
            state.record_iteration(response.tool_calls, response.usage);
        }
    }

    fn name(&self) -> &str {
        "StandardReactRunner"
    }
}

/// 选择 runner。
pub fn select_runner(spec: &SubAgentSpec) -> Box<dyn SubagentRunner> {
    let subagent_type = SubagentType::from_name(&spec.name);

    match subagent_type {
        Some(SubagentType::CodeExplorer) => {
            Box::new(SimpleReactRunner::from_type(SubagentType::CodeExplorer))
        }
        _ => Box::new(StandardReactRunner::from_spec(spec)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_result_success() {
        let result = AgentResult::success(vec![
            serde_json::json!({"role": "assistant", "content": "test"}),
        ]);
        assert!(result.success);
        assert!(result.error.is_none());
    }

    #[test]
    fn agent_result_fail() {
        let result = AgentResult::fail("Error".to_string(), vec![]);
        assert!(!result.success);
        assert_eq!(result.error, Some("Error".to_string()));
    }

    #[test]
    fn agent_result_merge_stats() {
        let mut result = AgentResult::success(vec![]);
        result.tool_call_count = 5;
        result.input_tokens = 100;

        let other = AgentResult {
            success: true,
            messages: vec![],
            error: None,
            tool_call_count: 3,
            input_tokens: 50,
            output_tokens: 25,
        };

        result.merge_stats(&other);
        assert_eq!(result.tool_call_count, 8);
        assert_eq!(result.input_tokens, 150);
    }

    #[test]
    fn simple_react_runner_new() {
        let runner = SimpleReactRunner::new(100, Duration::from_secs(600));
        assert_eq!(runner.max_iterations, 100);
    }

    #[test]
    fn simple_react_runner_from_type() {
        let runner = SimpleReactRunner::from_type(SubagentType::CodeExplorer);
        assert_eq!(runner.max_iterations, 100);
    }

    #[test]
    fn standard_react_runner_from_spec() {
        let spec = SubAgentSpec::new("Test", "Test", "prompt").with_max_steps(10);
        let runner = StandardReactRunner::from_spec(&spec);
        assert_eq!(runner.config.max_iterations, Some(10));
    }

    #[test]
    fn select_runner_for_explorer() {
        let spec = SubAgentSpec::new("Explore", "Code explorer", "prompt");
        let runner = select_runner(&spec);
        assert_eq!(runner.name(), "SimpleReactRunner");
    }

    #[test]
    fn select_runner_for_general() {
        let spec = SubAgentSpec::new("General", "General agent", "prompt");
        let runner = select_runner(&spec);
        assert_eq!(runner.name(), "StandardReactRunner");
    }

    #[test]
    fn loop_state_elapsed() {
        let state = LoopState::new();
        std::thread::sleep(Duration::from_millis(10));
        assert!(state.elapsed() >= Duration::from_millis(10));
    }

    #[test]
    fn token_usage_add_assign() {
        let mut usage = TokenUsage::new(100, 50);
        usage += TokenUsage::new(50, 25);
        assert_eq!(usage.input, 150);
        assert_eq!(usage.output, 75);
    }

    #[test]
    fn tool_error_display() {
        let err = ToolError::NotFound("Read".to_string());
        assert!(err.to_string().contains("Read"));

        let err = ToolError::PermissionDenied("no access".to_string());
        assert!(err.to_string().contains("no access"));
    }

    #[test]
    fn llm_error_display() {
        let err = LlmError::ApiError("connection failed".to_string());
        assert!(err.to_string().contains("connection failed"));
    }
}
