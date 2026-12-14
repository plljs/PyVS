//! 查询引擎。
//!
//! 本模块对齐 TS `QueryEngine.ts`，负责把用户消息、模型请求、工具执行和结果回灌
//! 组织成完整生命周期，并在取消、轮次上限、token budget 和 provider 错误处安全终止。

use crate::logging::{ApiLogger, RequestTimer};
use crate::retry::{RetryConfig, with_retry};
use crate::thinking::ThinkingConfig;
use crate::token_estimator::TokenEstimator;
use crate::{
    ApiCancellationToken, ApiError, ModelEventCallback, ModelProvider, ModelRequest, Usage,
};
use poem_i18n::t_with_params;
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, SessionId, ToolUseId};
use std::time::Duration;

/// 工具执行器 trait。
///
/// 抽象工具执行接口，允许查询引擎与工具系统解耦。
pub trait ToolExecutor {
    /// 返回当前执行器是否具备工具执行能力。
    ///
    /// 模型-only 查询必须在模型返回 `tool_use` 时失败关闭，不能伪造工具结果后继续循环。
    fn tools_enabled(&self) -> bool {
        true
    }

    /// 执行工具调用。
    ///
    /// `tool_name` 是工具名称；`tool_use_id` 是调用 ID；`input_json` 是输入 JSON。
    /// 返回值是 (结果内容, 是否为错误)。
    fn execute(&self, tool_name: &str, tool_use_id: &ToolUseId, input_json: &str)
    -> (String, bool);

    /// 执行工具调用并返回可选结构化模型回灌内容。
    ///
    /// 默认实现兼容旧 `(content, is_error)` 接口；具备 TS mapper 语义的执行器可以
    /// 覆盖该方法，直接返回 `tool_result.content` blocks，减少上层 JSON 特判。
    fn execute_result(
        &self,
        tool_name: &str,
        tool_use_id: &ToolUseId,
        input_json: &str,
    ) -> ToolExecutorResult {
        let (content, is_error) = self.execute(tool_name, tool_use_id, input_json);
        ToolExecutorResult::text(content, is_error)
    }

    /// 判断工具是否存在。
    fn has_tool(&self, name: &str) -> bool;
}

/// 工具执行器返回值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecutorResult {
    /// 工具结果文本，保留给事件和旧字符串 tool_result。
    pub content: String,
    /// 是否为错误结果。
    pub is_error: bool,
    /// 可选结构化 `tool_result.content`。
    pub content_blocks: Option<Vec<poem_protocol::ToolResultContentBlock>>,
}

impl ToolExecutorResult {
    /// 构造纯文本工具结果。
    pub fn text(content: String, is_error: bool) -> Self {
        Self {
            content,
            is_error,
            content_blocks: None,
        }
    }

    /// 构造带结构化模型回灌块的工具结果。
    pub fn with_blocks(
        content: String,
        is_error: bool,
        content_blocks: Vec<poem_protocol::ToolResultContentBlock>,
    ) -> Self {
        Self {
            content,
            is_error,
            content_blocks: Some(content_blocks),
        }
    }
}

/// 空工具执行器。
///
/// 不执行任何工具，用于不需要工具的场景。
#[derive(Debug, Clone)]
pub struct NoopToolExecutor;

impl ToolExecutor for NoopToolExecutor {
    fn tools_enabled(&self) -> bool {
        false
    }

    fn execute(
        &self,
        _tool_name: &str,
        _tool_use_id: &ToolUseId,
        _input_json: &str,
    ) -> (String, bool) {
        (t_with_params("api.queryEngineNoToolExecutor", &[]), true)
    }

    fn has_tool(&self, _name: &str) -> bool {
        false
    }
}

/// 查询引擎配置。
#[derive(Debug, Clone)]
pub struct QueryEngineConfig {
    /// 模型名称。
    pub model: String,
    /// 单次查询允许的最大工具调用轮次，防止工具循环无限延长。
    pub max_tool_rounds: u32,
    /// 每轮请求允许生成的最大 token 数。
    pub max_output_tokens: u64,
    /// 当前请求的 thinking 配置。
    pub thinking: ThinkingConfig,
    /// provider 请求失败时使用的重试策略。
    pub retry: RetryConfig,
    /// 单次 provider 请求的超时时间。
    pub timeout: Duration,
    /// 当前 turn 的输出 token 预算；未设置时不自动续写。
    pub token_budget: Option<u64>,
    /// token budget 自动续写次数上限。
    pub max_budget_continuations: u32,
}

impl QueryEngineConfig {
    /// 创建查询引擎配置。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            max_tool_rounds: 10,
            max_output_tokens: 4096,
            thinking: ThinkingConfig::default(),
            retry: RetryConfig::default_config(),
            timeout: Duration::from_secs(120),
            token_budget: None,
            max_budget_continuations: 10,
        }
    }

    /// 设置最大工具调用轮次。
    pub fn with_max_tool_rounds(mut self, rounds: u32) -> Self {
        self.max_tool_rounds = rounds;
        self
    }

    /// 设置最大输出 token 数。
    pub fn with_max_output_tokens(mut self, tokens: u64) -> Self {
        self.max_output_tokens = tokens;
        self
    }

    /// 设置 thinking 配置。
    pub fn with_thinking(mut self, thinking: ThinkingConfig) -> Self {
        self.thinking = thinking;
        self
    }

    /// 设置重试配置。
    pub fn with_retry(mut self, retry: RetryConfig) -> Self {
        self.retry = retry;
        self
    }

    /// 设置请求超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 设置当前 turn 的输出 token 预算。
    pub fn with_token_budget(mut self, budget: u64) -> Self {
        self.token_budget = Some(budget);
        self
    }

    /// 设置 token budget 自动续写次数上限。
    pub fn with_max_budget_continuations(mut self, continuations: u32) -> Self {
        self.max_budget_continuations = continuations;
        self
    }
}

/// 查询引擎状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryEngineState {
    /// 空闲状态。
    Idle,
    /// 查询运行中。
    Running,
    /// 工具执行中。
    ToolExecution,
    /// 完成。
    Finished,
    /// 失败。
    Failed,
    /// 取消。
    Cancelled,
}

/// 查询引擎。
///
/// 查询引擎管理完整的查询生命周期，包括消息构建、API 调用、工具执行和事件产出。
/// 支持多轮工具调用循环：模型返回 tool_use → 执行工具 → 将结果反馈给模型 → 重复。
pub struct QueryEngine<P: ModelProvider, E: ToolExecutor = NoopToolExecutor> {
    /// 模型 provider。
    provider: P,
    /// 工具执行器。
    tool_executor: E,
    /// 配置。
    config: QueryEngineConfig,
    /// 日志收集器。
    logger: ApiLogger,
    /// Token 估算器。
    estimator: TokenEstimator,
    /// 当前状态。
    state: QueryEngineState,
    /// 累积的 usage。
    total_usage: Usage,
    /// 取消标志。
    cancelled: bool,
    /// 令牌会传递给每一轮模型请求。
    cancellation_token: ApiCancellationToken,
}

impl<P: ModelProvider> QueryEngine<P, NoopToolExecutor> {
    /// 创建不带工具执行的查询引擎。
    pub fn new(provider: P, config: QueryEngineConfig) -> Self {
        Self {
            provider,
            tool_executor: NoopToolExecutor,
            config,
            logger: ApiLogger::new(),
            estimator: TokenEstimator::default_estimator(),
            state: QueryEngineState::Idle,
            total_usage: Usage::default(),
            cancelled: false,
            cancellation_token: ApiCancellationToken::new(),
        }
    }
}

impl<P: ModelProvider, E: ToolExecutor> QueryEngine<P, E> {
    /// 创建带工具执行器的查询引擎。
    pub fn with_tool_executor(provider: P, tool_executor: E, config: QueryEngineConfig) -> Self {
        Self {
            provider,
            tool_executor,
            config,
            logger: ApiLogger::new(),
            estimator: TokenEstimator::default_estimator(),
            state: QueryEngineState::Idle,
            total_usage: Usage::default(),
            cancelled: false,
            cancellation_token: ApiCancellationToken::new(),
        }
    }

    /// 获取当前状态。
    pub fn state(&self) -> &QueryEngineState {
        &self.state
    }

    /// 获取日志收集器。
    pub fn logger(&self) -> &ApiLogger {
        &self.logger
    }

    /// 获取总 usage。
    pub fn total_usage(&self) -> &Usage {
        &self.total_usage
    }

    /// 取消查询。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.cancellation_token.cancel();
    }

    /// 获取请求取消令牌，供调用方在异步执行中取消。
    pub fn cancellation_token(&self) -> ApiCancellationToken {
        self.cancellation_token.clone()
    }

    /// 执行查询。
    ///
    /// `session_id` 是会话 ID；`messages` 是输入消息列表。
    /// 返回值是查询事件序列。
    ///
    /// 执行流程：
    /// 1. 发送消息到模型
    /// 2. 检查响应中的 tool_use 块
    /// 3. 如果有工具调用，执行工具并将结果反馈给模型
    /// 4. 重复直到无工具调用或达到最大轮次
    pub fn run(
        &mut self,
        session_id: SessionId,
        messages: Vec<Message>,
    ) -> Result<Vec<QueryEvent>, ApiError> {
        self.state = QueryEngineState::Running;
        self.cancelled = false;
        // `all_events` 保存完整生命周期，`current_messages` 随工具结果和续写提示逐轮增长。
        let mut all_events = Vec::new();
        let mut current_messages = messages;
        // `round` 只统计工具回灌轮次；预算续写使用独立计数，避免混淆两类循环。
        let mut round = 0u32;
        let mut budget_continuation_count = 0u32;
        // 两个快照用于判断本轮输出是否仍有足够增量，防止低收益续写无限进行。
        let mut last_budget_check_output_tokens = 0u64;
        let mut last_budget_delta_tokens = 0u64;

        // 发送查询开始事件，调用方可据此建立当前 session 的生命周期。
        // 发送查询开始事件
        all_events.push(QueryEvent::Started {
            session_id: session_id.clone(),
        });

        loop {
            // 每轮先处理取消和轮次上限，避免在已终止的查询上继续发送 provider 请求。
            // 检查取消
            if self.cancelled {
                self.state = QueryEngineState::Cancelled;
                all_events.push(QueryEvent::Error {
                    error_type: "cancelled".to_string(),
                    message: t_with_params("api.queryCancelled", &[]),
                });
                return Ok(all_events);
            }

            // 检查轮次限制
            if round >= self.config.max_tool_rounds {
                self.state = QueryEngineState::Failed;
                all_events.push(QueryEvent::Error {
                    error_type: "max_tool_rounds_exceeded".to_string(),
                    message: t_with_params(
                        "api.toolCallExceedsMaxRounds",
                        &[("limit", &self.config.max_tool_rounds.to_string())],
                    ),
                });
                return Ok(all_events);
            }

            // `estimate_request` 仅用于预算观测；真正的请求仍由下面的 `ModelRequest` 构造完成。
            // 估算 token 数
            let _estimated = self
                .estimator
                .estimate_request(&current_messages, self.config.max_output_tokens);

            // 请求携带同一个取消令牌，使 provider 层也能感知引擎取消。
            // 构造请求
            let request = ModelRequest::new(
                session_id.clone(),
                &self.config.model,
                current_messages.clone(),
            )?
            .with_max_tokens(self.config.max_output_tokens as usize)
            .with_cancellation_token(self.cancellation_token.clone());

            // 为每轮生成稳定的本地请求编号，日志计时器覆盖重试包装后的完整调用。
            // 记录请求开始
            let request_id = format!("req-{round}");
            self.logger
                .log_request_start(&request_id, &self.config.model);
            let timer = RequestTimer::start();

            // 重试只包裹 provider 调用；请求对象保持不变，确保每次尝试使用同一输入。
            // 执行带重试的 API 调用
            let response = with_retry(&self.config.retry, || {
                self.provider.stream_message(request.clone())
            })?;

            // 只有 provider 成功返回后才写入完成日志，并把本轮 usage 合并到总计。
            // 记录请求完成
            let duration = timer.elapsed();
            self.logger
                .log_request_end(&request_id, &self.config.model, duration, &response.usage);

            // 累积 usage
            self.total_usage.input_tokens += response.usage.input_tokens;
            self.total_usage.output_tokens += response.usage.output_tokens;

            // 发送 usage 事件
            all_events.push(QueryEvent::Usage {
                input_tokens: response.usage.input_tokens,
                output_tokens: response.usage.output_tokens,
            });

            // 将 provider 返回的增量事件原样转发，同时收集最终消息中的 tool_use。
            // 从响应事件中提取消息和工具调用
            let mut assistant_message = None;
            let mut tool_calls = Vec::new();

            for event in &response.events {
                match event {
                    QueryEvent::AssistantDelta { text } => {
                        all_events.push(QueryEvent::AssistantDelta { text: text.clone() });
                    }
                    QueryEvent::ThinkingDelta { thinking } => {
                        all_events.push(QueryEvent::ThinkingDelta {
                            thinking: thinking.clone(),
                        });
                    }
                    QueryEvent::Message { message } => {
                        // `Message` 是后续回灌所需的完整 assistant 消息；同时扫描其中的 tool_use。
                        // 提取工具调用
                        for block in &message.content {
                            if let ContentBlock::ToolUse {
                                id,
                                name,
                                input_json,
                            } = block
                            {
                                tool_calls.push((id.clone(), name.clone(), input_json.clone()));
                            }
                        }
                        assistant_message = Some(message.clone());
                        all_events.push(QueryEvent::Message {
                            message: message.clone(),
                        });
                    }
                    QueryEvent::ToolStarted { tool_use } => {
                        all_events.push(QueryEvent::ToolStarted {
                            tool_use: tool_use.clone(),
                        });
                    }
                    QueryEvent::ToolProgress {
                        tool_use_id,
                        message,
                    } => {
                        all_events.push(QueryEvent::ToolProgress {
                            tool_use_id: tool_use_id.clone(),
                            message: message.clone(),
                        });
                    }
                    QueryEvent::ToolFinished { result } => {
                        all_events.push(QueryEvent::ToolFinished {
                            result: result.clone(),
                        });
                    }
                    QueryEvent::ToolFailed { tool_use_id, error } => {
                        all_events.push(QueryEvent::ToolFailed {
                            tool_use_id: tool_use_id.clone(),
                            error: error.clone(),
                        });
                    }
                    QueryEvent::Ping => {
                        all_events.push(QueryEvent::Ping);
                    }
                    _ => {}
                }
            }

            // 没有 tool_use 时先尝试按 token budget 续写；续写也不应绕过整体轮次控制。
            // 如果没有工具调用，查询完成
            if tool_calls.is_empty() {
                // 把完整 assistant 消息和内部标记的续写提示追加到下一轮，要求模型在同一任务上下文中继续。
                if let Some(nudge_message) = self.token_budget_continuation_message(
                    budget_continuation_count,
                    self.total_usage.output_tokens,
                    self.total_usage
                        .output_tokens
                        .saturating_sub(last_budget_check_output_tokens),
                    last_budget_delta_tokens,
                ) {
                    if let Some(assistant_msg) = &assistant_message {
                        current_messages.push(assistant_msg.clone());
                    }
                    current_messages
                        .push(Message::text(MessageRole::User, nudge_message).with_meta(true));
                    budget_continuation_count += 1;
                    last_budget_delta_tokens = self
                        .total_usage
                        .output_tokens
                        .saturating_sub(last_budget_check_output_tokens);
                    last_budget_check_output_tokens = self.total_usage.output_tokens;
                    continue;
                }

                self.state = QueryEngineState::Finished;
                all_events.push(QueryEvent::Finished {
                    session_id: session_id.clone(),
                });
                return Ok(all_events);
            }

            // model-only 模式不允许伪造 tool_result；直接失败关闭，避免模型继续依赖未执行的工具。
            if !self.tool_executor.tools_enabled() {
                self.state = QueryEngineState::Failed;
                all_events.push(QueryEvent::Error {
                    error_type: "tool_executor_unavailable".to_string(),
                    message: t_with_params(
                        "api.modelRequestedToolButNoExecutor",
                        &[(
                            "tools",
                            &tool_calls
                                .iter()
                                .map(|(_, name, _)| name.as_str())
                                .collect::<Vec<_>>()
                                .join(", "),
                        )],
                    ),
                });
                return Ok(all_events);
            }

            // 逐个执行 tool_use；每次执行前再次检查取消，避免批量工具中途继续产生副作用。
            // 执行工具调用
            self.state = QueryEngineState::ToolExecution;
            let mut tool_results = Vec::new();

            for (tool_use_id, tool_name, input_json) in &tool_calls {
                // 检查取消
                if self.cancelled {
                    self.state = QueryEngineState::Cancelled;
                    all_events.push(QueryEvent::Error {
                        error_type: "cancelled".to_string(),
                        message: t_with_params("api.queryCancelled", &[]),
                    });
                    return Ok(all_events);
                }

                // 先验证协议 ID 和名称，再向调用方发出开始事件。
                // 发送工具开始事件
                let tool_use = poem_protocol::ToolUse::new(
                    tool_use_id.clone(),
                    tool_name.clone(),
                    input_json.clone(),
                )
                .map_err(|e| ApiError::InvalidRequest {
                    reason: t_with_params(
                        "api.toolCallProtocolError",
                        &[("error", &e.to_string())],
                    ),
                })?;
                all_events.push(QueryEvent::ToolStarted {
                    tool_use: tool_use.clone(),
                });

                // 不存在的工具按错误结果回灌；这样模型能收到明确失败，而不是得到伪造成功数据。
                // 执行工具
                let execution_result = if self.tool_executor.has_tool(tool_name) {
                    self.tool_executor
                        .execute_result(tool_name, tool_use_id, input_json)
                } else {
                    ToolExecutorResult::text(
                        t_with_params("api.toolNotExist", &[("name", tool_name)]),
                        true,
                    )
                };

                // 统一把执行器输出封装为协议 ToolResult；结构化 blocks 另行保存供下一轮请求使用。
                // 创建工具结果
                let tool_result = poem_protocol::ToolResult::new(
                    tool_use_id.clone(),
                    execution_result.content.clone(),
                    execution_result.is_error,
                );

                // 发送工具完成/失败事件
                if execution_result.is_error {
                    all_events.push(QueryEvent::ToolFailed {
                        tool_use_id: tool_use_id.clone(),
                        error: execution_result.content,
                    });
                } else {
                    all_events.push(QueryEvent::ToolFinished {
                        result: tool_result.clone(),
                    });
                }

                tool_results.push((tool_result, execution_result.content_blocks));
            }

            // assistant tool_use 必须先回灌，再追加同一条 user 消息中的全部 tool_result。
            // 构造包含工具结果的消息，反馈给模型
            // 先添加助手消息（包含工具调用）
            if let Some(assistant_msg) = &assistant_message {
                current_messages.push(assistant_msg.clone());
            }

            // 添加用户消息（包含工具结果）
            let tool_result_blocks: Vec<ContentBlock> = tool_results
                .iter()
                .map(|(result, content_blocks)| {
                    tool_result_to_content_block_with_blocks(result, content_blocks.as_deref())
                })
                .collect();
            current_messages.push(Message::new(MessageRole::User, tool_result_blocks));

            round += 1;
            budget_continuation_count = 0;
            last_budget_check_output_tokens = self.total_usage.output_tokens;
            last_budget_delta_tokens = 0;
        }
    }

    fn token_budget_continuation_message(
        &self,
        continuation_count: u32,
        used_output_tokens: u64,
        delta_tokens: u64,
        last_delta_tokens: u64,
    ) -> Option<String> {
        // 未配置预算、预算为零或达到续写上限时，立即结束续写判断。
        let budget = self.config.token_budget?;
        if budget == 0 || continuation_count >= self.config.max_budget_continuations {
            return None;
        }

        // 连续低于 500 token 的增量视为收益递减，避免预算续写在尾部反复空转。
        let is_diminishing =
            continuation_count >= 3 && delta_tokens < 500 && last_delta_tokens < 500;
        let should_continue =
            !is_diminishing && (used_output_tokens as f64) < (budget as f64 * 0.9);
        if !should_continue {
            return None;
        }

        // 续写提示包含当前使用量，帮助模型判断剩余预算并继续原任务。
        let pct = ((used_output_tokens as f64 / budget as f64) * 100.0).round() as u64;
        Some(t_with_params(
            "api.tokenBudgetUsage",
            &[
                ("pct", &pct.to_string()),
                ("used", &used_output_tokens.to_string()),
                ("budget", &budget.to_string()),
            ],
        ))
    }

    /// 重置引擎状态。
    pub fn reset(&mut self) {
        self.state = QueryEngineState::Idle;
        self.logger.clear();
        self.total_usage = Usage::default();
        self.cancelled = false;
    }

    /// 流式执行查询。
    ///
    /// 对齐 TS 的流式查询行为：将 `run()` 的结果通过 tokio channel
    /// 逐步发送，使调用方（TUI/CLI）可以实时处理事件而不必等待完整结果。
    ///
    /// 返回一个 `tokio::sync::mpsc::Receiver`，调用方可以异步接收 `QueryEvent`。
    /// 当所有事件发送完毕后，channel 自动关闭。
    ///
    /// # 使用示例
    ///
    /// ```ignore
    /// let rx = engine.run_streaming(session_id, messages)?;
    /// while let Some(event) = rx.blocking_recv() {
    ///     // 实时处理事件
    ///     handle_event(event);
    /// }
    /// ```
    pub fn run_streaming(
        &mut self,
        session_id: SessionId,
        messages: Vec<Message>,
    ) -> Result<tokio::sync::mpsc::Receiver<QueryEvent>, ApiError>
    where
        P: Clone + Send + Sync + 'static,
    {
        self.state = QueryEngineState::Running;
        self.cancelled = false;
        self.cancellation_token = ApiCancellationToken::new();
        let (tx, rx) = tokio::sync::mpsc::channel(256);
        let token = self.cancellation_token.clone();
        let provider = self.provider.clone();
        let model = self.config.model.clone();
        let max_output_tokens = self.config.max_output_tokens as usize;
        let tx_for_worker = tx.clone();
        // 单独线程负责阻塞式 provider 回调，避免在调用方线程阻塞接收 channel。
        std::thread::spawn(move || {
            // 构造失败也通过事件回传，保持流式调用方只需监听一个 channel。
            let request = match ModelRequest::new(session_id, &model, messages) {
                Ok(request) => request
                    .with_max_tokens(max_output_tokens)
                    .with_cancellation_token(token),
                Err(error) => {
                    let _ = tx_for_worker.blocking_send(QueryEvent::Error {
                        error_type: error.error_code().to_string(),
                        message: error.detail(),
                    });
                    return;
                }
            };
            // callback 只负责把 provider 产生的事件转入有界 channel；发送失败表示接收方已关闭。
            let mut callback: ModelEventCallback<'_> = Box::new(move |event| {
                if let crate::ModelStreamEvent::Query(event) = event {
                    let _ = tx_for_worker.blocking_send(event.clone());
                }
            });
            if let Err(error) = provider.stream_message_with_callback(request, &mut callback) {
                let _ = tx.blocking_send(QueryEvent::Error {
                    error_type: error.error_code().to_string(),
                    message: error.detail(),
                });
            }
        });
        Ok(rx)
    }
}

/// 将工具执行结果和执行器显式返回的结构化块转为模型消息 content block。
fn tool_result_to_content_block_with_blocks(
    result: &poem_protocol::ToolResult,
    content_blocks: Option<&[poem_protocol::ToolResultContentBlock]>,
) -> ContentBlock {
    // 显式 blocks 优先于 JSON 推断；只有成功结果才允许使用结构化内容。
    if !result.is_error
        && let Some(blocks) = content_blocks
        && !blocks.is_empty()
    {
        return ContentBlock::ToolResultBlocks {
            tool_use_id: result.tool_use_id.clone(),
            content: blocks.to_vec(),
            is_error: result.is_error,
        };
    }
    if !result.is_error
        && let Some(blocks) = parse_structured_tool_result_blocks(&result.content)
    {
        return ContentBlock::ToolResultBlocks {
            tool_use_id: result.tool_use_id.clone(),
            content: blocks,
            is_error: result.is_error,
        };
    }
    // JSON 解析失败或形状不匹配时保留纯文本，确保工具结果不会因 mapper 失败而丢失。
    ContentBlock::ToolResult {
        tool_use_id: result.tool_use_id.clone(),
        content: result.content.clone(),
        is_error: result.is_error,
    }
}

/// 从工具结果 JSON 中提取结构化内容块。
///
/// Rust `ToolSearchTool`/`Read` 会在内部 JSON 中保存 TS mapper 所需结构；
/// 只有字段形状完全有效时才返回结构化块。
fn parse_structured_tool_result_blocks(
    content: &str,
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    // 依次尝试各工具的 JSON 形状；全部不匹配时返回 None，由上层使用原始文本。
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    parse_tool_reference_result_blocks(&value)
        .or_else(|| parse_read_image_result_blocks(&value))
        .or_else(|| parse_read_pdf_text_result_blocks(&value))
        .or_else(|| parse_shell_image_result_blocks(&value))
}

/// 从 `ToolSearch` 输出提取 `tool_reference` 内容块。
fn parse_tool_reference_result_blocks(
    value: &serde_json::Value,
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    let references = value.get("toolReferences")?.as_array()?;
    if references.is_empty() {
        return None;
    }
    references
        .iter()
        .map(|reference| {
            let object = reference.as_object()?;
            if object.get("type")?.as_str()? != "tool_reference" {
                return None;
            }
            let tool_name = object.get("tool_name")?.as_str()?;
            Some(poem_protocol::ToolResultContentBlock::ToolReference {
                tool_name: tool_name.to_string(),
            })
        })
        .collect()
}

/// 从 `Read` image 输出提取 TS image content block。
fn parse_read_image_result_blocks(
    value: &serde_json::Value,
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    if value.get("type")?.as_str()? != "image" {
        return None;
    }
    let media_type = value.get("file")?.get("type")?.as_str()?;
    let data = value.get("file")?.get("base64")?.as_str()?;
    if !media_type.starts_with("image/") || data.is_empty() {
        return None;
    }
    Some(vec![poem_protocol::ToolResultContentBlock::Image {
        media_type: media_type.to_string(),
        data: data.to_string(),
    }])
}

/// 从 `Read` PDF/parts 输出提取 TS 文本摘要 tool_result block。
fn parse_read_pdf_text_result_blocks(
    value: &serde_json::Value,
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    let text = read_pdf_result_text(value)?;
    Some(vec![poem_protocol::ToolResultContentBlock::Text { text }])
}

/// 复刻 TS FileReadTool 对 PDF/parts 的模型可见摘要。
fn read_pdf_result_text(value: &serde_json::Value) -> Option<String> {
    let file = value.get("file")?;
    let file_path = file.get("filePath")?.as_str()?;
    let original_size = file.get("originalSize")?.as_u64()?;
    match value.get("type")?.as_str()? {
        "pdf" => Some(format!(
            "PDF file read: {file_path} ({})",
            format_ts_file_size(original_size)
        )),
        "parts" => {
            let count = file.get("count")?.as_u64()?;
            Some(format!(
                "PDF pages extracted: {count} page(s) from {file_path} ({})",
                format_ts_file_size(original_size)
            ))
        }
        _ => None,
    }
}

/// 复刻 TS `formatFileSize` 的 KB/MB/GB 显示规则。
fn format_ts_file_size(size_in_bytes: u64) -> String {
    let kb = size_in_bytes as f64 / 1024.0;
    if kb < 1.0 {
        return format!("{size_in_bytes} bytes");
    }
    if kb < 1024.0 {
        return format_one_decimal_trim_zero(kb, "KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format_one_decimal_trim_zero(mb, "MB");
    }
    let gb = mb / 1024.0;
    format_one_decimal_trim_zero(gb, "GB")
}

/// 格式化一位小数并去掉 `.0`，对齐 TS `toFixed(1).replace(/\.0$/, '')`。
fn format_one_decimal_trim_zero(value: f64, suffix: &str) -> String {
    let mut formatted = format!("{value:.1}");
    if formatted.ends_with(".0") {
        formatted.truncate(formatted.len() - 2);
    }
    format!("{formatted}{suffix}")
}

/// 从 Bash/PowerShell 输出提取 TS image tool_result content block。
fn parse_shell_image_result_blocks(
    value: &serde_json::Value,
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    if !value.get("isImage")?.as_bool()? {
        return None;
    }
    let stdout = value.get("stdout")?.as_str()?;
    let (media_type, data) = parse_image_data_uri(stdout)?;
    Some(vec![poem_protocol::ToolResultContentBlock::Image {
        media_type,
        data,
    }])
}

/// 解析 `data:image/...;base64,...`，失败时保持原文本路径。
fn parse_image_data_uri(stdout: &str) -> Option<(String, String)> {
    let trimmed = stdout.trim();
    let rest = trimmed.strip_prefix("data:")?;
    let (media_type, data) = rest.split_once(";base64,")?;
    if !media_type.starts_with("image/") || media_type.len() <= "image/".len() || data.is_empty() {
        return None;
    }
    if !media_type
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '+' | '_' | '-'))
    {
        return None;
    }
    Some((media_type.to_string(), data.to_string()))
}

/// 查询结果。
#[derive(Debug, Clone)]
pub struct QueryResult {
    /// 查询事件。
    pub events: Vec<QueryEvent>,
    /// 总 usage。
    pub usage: Usage,
    /// 是否有工具调用。
    pub has_tool_calls: bool,
    /// 是否达到最大轮次。
    pub hit_max_rounds: bool,
}

impl QueryResult {
    /// 从事件序列构建查询结果。
    pub fn from_events(events: Vec<QueryEvent>, usage: Usage) -> Self {
        let has_tool_calls = events.iter().any(|event| {
            matches!(
                event,
                QueryEvent::Message { message }
                    if message.content.iter().any(|block| {
                        matches!(block, poem_protocol::ContentBlock::ToolUse { .. })
                    })
            )
        });
        Self {
            events,
            usage,
            has_tool_calls,
            hit_max_rounds: false,
        }
    }

    /// 获取助手回复文本。
    pub fn assistant_text(&self) -> Option<String> {
        let mut texts = Vec::new();
        for event in &self.events {
            if let QueryEvent::AssistantDelta { text } = event {
                texts.push(text.clone());
            }
        }
        if texts.is_empty() {
            None
        } else {
            Some(texts.join(""))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ConfigurableMockProvider, MockModelProvider, MockResponse, ModelRequest,
        ModelStreamResponse,
    };
    use poem_protocol::{MessageRole, ToolUseId};
    use std::cell::RefCell;

    /// 测试工具执行器，返回固定结果。
    #[derive(Debug, Clone)]
    struct MockToolExecutor {
        /// 工具执行结果。
        results: std::collections::HashMap<String, (String, bool)>,
    }

    impl MockToolExecutor {
        fn new() -> Self {
            Self {
                results: std::collections::HashMap::new(),
            }
        }

        fn with_result(mut self, tool_name: &str, content: &str, is_error: bool) -> Self {
            self.results
                .insert(tool_name.to_string(), (content.to_string(), is_error));
            self
        }
    }

    impl ToolExecutor for MockToolExecutor {
        fn execute(
            &self,
            tool_name: &str,
            _tool_use_id: &ToolUseId,
            _input_json: &str,
        ) -> (String, bool) {
            self.results.get(tool_name).cloned().unwrap_or_else(|| {
                (
                    t_with_params("api.toolNotConfigured", &[("name", tool_name)]),
                    true,
                )
            })
        }

        fn has_tool(&self, name: &str) -> bool {
            self.results.contains_key(name)
        }
    }

    /// 记录请求消息的 provider，用于验证 query loop 续写是否真实进入下一次模型请求。
    #[derive(Debug, Clone)]
    struct RecordingProvider {
        responses: Vec<MockResponse>,
        index: std::cell::Cell<usize>,
        requests: std::rc::Rc<RefCell<Vec<Vec<Message>>>>,
    }

    impl RecordingProvider {
        fn new(responses: Vec<MockResponse>) -> Self {
            Self {
                responses,
                index: std::cell::Cell::new(0),
                requests: std::rc::Rc::new(RefCell::new(Vec::new())),
            }
        }

        fn requests(&self) -> std::rc::Rc<RefCell<Vec<Vec<Message>>>> {
            self.requests.clone()
        }
    }

    impl ModelProvider for RecordingProvider {
        fn name(&self) -> &'static str {
            "recording"
        }

        fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            self.requests.borrow_mut().push(request.messages);
            let current_index = self.index.get();
            let response = self
                .responses
                .get(current_index)
                .cloned()
                .unwrap_or_else(|| MockResponse::text("fallback"));
            self.index.set(current_index + 1);
            Ok(ModelStreamResponse {
                events: response.events,
                usage: response.usage,
                stop_reason: response.stop_reason,
            })
        }
    }

    #[test]
    fn query_engine_runs_basic_query() {
        let provider = MockModelProvider::new();
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        let session_id = SessionId::new("session-engine").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        let events = engine.run(session_id, messages).unwrap();
        assert!(!events.is_empty());
        assert!(matches!(engine.state(), QueryEngineState::Finished));
    }

    #[test]
    fn query_engine_tracks_usage() {
        let provider = MockModelProvider::new();
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        let session_id = SessionId::new("session-usage").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        engine.run(session_id, messages).unwrap();
        assert!(engine.total_usage().total_tokens() > 0);
    }

    #[test]
    fn query_result_extracts_text() {
        let provider = MockModelProvider::new();
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        let session_id = SessionId::new("session-text").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        let events = engine.run(session_id, messages).unwrap();
        let result = QueryResult::from_events(events, engine.total_usage().clone());
        let text = result.assistant_text();
        assert!(text.is_some());
    }

    #[test]
    fn query_engine_config_builder() {
        let config = QueryEngineConfig::new("test-model")
            .with_max_tool_rounds(5)
            .with_max_output_tokens(8192)
            .with_thinking(ThinkingConfig::on())
            .with_timeout(Duration::from_secs(60))
            .with_token_budget(1000)
            .with_max_budget_continuations(2);

        assert_eq!(config.model, "test-model");
        assert_eq!(config.max_tool_rounds, 5);
        assert_eq!(config.max_output_tokens, 8192);
        assert!(config.thinking.is_enabled());
        assert_eq!(config.token_budget, Some(1000));
        assert_eq!(config.max_budget_continuations, 2);
    }

    #[test]
    fn query_engine_with_tool_executor() {
        let provider = MockModelProvider::new();
        let tool_executor = MockToolExecutor::new().with_result("Echo", "echo result", false);
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::with_tool_executor(provider, tool_executor, config);

        let session_id = SessionId::new("session-tool").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        let events = engine.run(session_id, messages).unwrap();
        assert!(!events.is_empty());
        assert!(matches!(engine.state(), QueryEngineState::Finished));
    }

    #[test]
    fn model_only_query_engine_fails_closed_on_tool_use() {
        let provider = ConfigurableMockProvider::new(vec![MockResponse::tool_use(
            "toolu-model-only",
            "Echo",
            "{}",
        )]);
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        let events = engine
            .run(
                SessionId::new("session-model-only-tool").unwrap(),
                vec![Message::text(MessageRole::User, "hello")],
            )
            .unwrap();

        assert!(matches!(engine.state(), QueryEngineState::Failed));
        assert!(events.iter().any(|event| matches!(
            event,
            QueryEvent::Error { error_type, .. } if error_type == "tool_executor_unavailable"
        )));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, QueryEvent::ToolStarted { .. }))
        );
    }

    #[test]
    fn query_engine_maps_tool_search_result_to_tool_reference_blocks() {
        let content = serde_json::json!({
            "matches": ["Read"],
            "query": "Read",
            "total_deferred_tools": 1,
            "toolReferences": [
                {"type": "tool_reference", "tool_name": "Read"}
            ]
        })
        .to_string();
        let result =
            poem_protocol::ToolResult::new(ToolUseId::new("tool-search").unwrap(), content, false);
        let block = super::tool_result_to_content_block_with_blocks(&result, None);
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-search"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::ToolReference { tool_name }]
                        if tool_name == "Read"
                )
        ));
    }

    #[test]
    fn query_engine_maps_read_image_result_to_image_block() {
        let content = serde_json::json!({
            "type": "image",
            "file": {
                "filePath": "chart.png",
                "type": "image/png",
                "base64": "YWJj",
                "originalSize": 3
            }
        })
        .to_string();
        let result = poem_protocol::ToolResult::new(
            ToolUseId::new("tool-read-image").unwrap(),
            content,
            false,
        );
        let block = super::tool_result_to_content_block_with_blocks(&result, None);
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-read-image"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::Image { media_type, data }]
                        if media_type == "image/png" && data == "YWJj"
                )
        ));
    }

    #[test]
    fn query_engine_maps_read_pdf_result_to_text_block() {
        let content = serde_json::json!({
            "type": "pdf",
            "file": {
                "filePath": "D:/repo/manual.pdf",
                "base64": "JVBERi0=",
                "originalSize": 1024
            }
        })
        .to_string();
        let result = poem_protocol::ToolResult::new(
            ToolUseId::new("tool-read-pdf").unwrap(),
            content,
            false,
        );
        let block = super::tool_result_to_content_block_with_blocks(&result, None);
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-read-pdf"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::Text { text }]
                        if text == "PDF file read: D:/repo/manual.pdf (1KB)"
                )
        ));
    }

    #[test]
    fn query_engine_maps_read_pdf_parts_result_to_text_block() {
        let content = serde_json::json!({
            "type": "parts",
            "file": {
                "filePath": "D:/repo/manual.pdf",
                "originalSize": 1024 * 1024,
                "count": 2,
                "outputDir": "D:/tmp/pdf-pages"
            }
        })
        .to_string();
        let result = poem_protocol::ToolResult::new(
            ToolUseId::new("tool-read-parts").unwrap(),
            content,
            false,
        );
        let block = super::tool_result_to_content_block_with_blocks(&result, None);
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-read-parts"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::Text { text }]
                        if text == "PDF pages extracted: 2 page(s) from D:/repo/manual.pdf (1MB)"
                )
        ));
    }

    #[test]
    fn query_engine_maps_shell_image_stdout_to_image_block() {
        let content = serde_json::json!({
            "stdout": "data:image/png;base64,YWJj",
            "stderr": "",
            "interrupted": false,
            "exitCode": 0,
            "durationMs": 1,
            "isImage": true
        })
        .to_string();
        let result = poem_protocol::ToolResult::new(
            ToolUseId::new("tool-shell-image").unwrap(),
            content,
            false,
        );
        let block = super::tool_result_to_content_block_with_blocks(&result, None);
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-shell-image"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::Image { media_type, data }]
                        if media_type == "image/png" && data == "YWJj"
                )
        ));
    }

    #[test]
    fn query_engine_prefers_explicit_tool_result_blocks() {
        let result = poem_protocol::ToolResult::new(
            ToolUseId::new("tool-explicit").unwrap(),
            "plain fallback".to_string(),
            false,
        );
        let explicit_blocks = vec![poem_protocol::ToolResultContentBlock::Text {
            text: "explicit".to_string(),
        }];
        let block =
            super::tool_result_to_content_block_with_blocks(&result, Some(&explicit_blocks));
        assert!(matches!(
            block,
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error: false
            } if tool_use_id.as_str() == "tool-explicit"
                && matches!(
                    content.as_slice(),
                    [poem_protocol::ToolResultContentBlock::Text { text }]
                        if text == "explicit"
                )
        ));
    }

    #[test]
    fn query_engine_reports_error_when_tool_round_limit_is_hit() {
        let provider = ConfigurableMockProvider::new(vec![MockResponse::tool_use(
            "toolu-round-limit",
            "Echo",
            "{}",
        )]);
        let tool_executor = MockToolExecutor::new().with_result("Echo", "echo result", false);
        let config = QueryEngineConfig::new("mock-model").with_max_tool_rounds(1);
        let mut engine = QueryEngine::with_tool_executor(provider, tool_executor, config);

        let session_id = SessionId::new("session-round-limit").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        let events = engine.run(session_id, messages).unwrap();
        assert!(matches!(engine.state(), QueryEngineState::Failed));
        assert!(events.iter().any(|event| matches!(
            event,
            QueryEvent::Error { error_type, .. } if error_type == "max_tool_rounds_exceeded"
        )));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, QueryEvent::Finished { .. }))
        );
    }

    #[test]
    fn query_engine_token_budget_continuation_requeries_with_meta_nudge() {
        let provider = RecordingProvider::new(vec![
            MockResponse::text("part one"),
            MockResponse {
                events: MockResponse::text("part two").events,
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 45,
                    ..Default::default()
                },
                stop_reason: Some("end_turn".to_string()),
            },
        ]);
        let requests = provider.requests();
        let config = QueryEngineConfig::new("mock-model")
            .with_token_budget(50)
            .with_max_budget_continuations(3);
        let mut engine = QueryEngine::new(provider, config);

        let session_id = SessionId::new("session-budget-continuation").unwrap();
        let messages = vec![Message::text(MessageRole::User, "finish the task")];

        let events = engine.run(session_id, messages).unwrap();
        assert!(matches!(engine.state(), QueryEngineState::Finished));
        assert!(events.iter().any(|event| matches!(
            event,
            QueryEvent::AssistantDelta { text } if text == "part one"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            QueryEvent::AssistantDelta { text } if text == "part two"
        )));

        let requests = requests.borrow();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].len(), 3);
        assert!(matches!(requests[1][1].role, MessageRole::Assistant));
        assert!(requests[1][2].is_meta);
        assert!(matches!(requests[1][2].role, MessageRole::User));
        assert!(requests[1][2].text_content().contains("请继续完成任务"));
    }

    #[test]
    fn query_engine_cancel() {
        let provider = MockModelProvider::new();
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        // 验证取消标志
        engine.cancel();
        assert!(engine.cancelled);

        // 重置后运行应该成功
        engine.reset();
        assert!(!engine.cancelled);

        let session_id = SessionId::new("session-cancel").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        let events = engine.run(session_id, messages).unwrap();
        // Mock provider 立即返回，所以不会触发取消
        // 但引擎应该正常完成
        assert!(matches!(engine.state(), QueryEngineState::Finished));
        assert!(!events.is_empty());
    }

    #[test]
    fn query_engine_reset() {
        let provider = MockModelProvider::new();
        let config = QueryEngineConfig::new("mock-model");
        let mut engine = QueryEngine::new(provider, config);

        let session_id = SessionId::new("session-reset").unwrap();
        let messages = vec![Message::text(MessageRole::User, "hello")];

        engine.run(session_id, messages).unwrap();
        assert!(engine.total_usage().total_tokens() > 0);

        engine.reset();
        assert_eq!(engine.total_usage().total_tokens(), 0);
        assert!(matches!(engine.state(), QueryEngineState::Idle));
    }
}
