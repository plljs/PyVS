//! PoemAI 上下文压缩器模块。
//!
//! 管理消息历史的压缩和优化，对齐旧实现中的 compact 逻辑。
//! 当消息历史的 token 估算超过阈值时，自动截断旧消息并插入压缩标记。
//! 支持多种压缩策略：截断、摘要、snip、微压缩、上下文折叠和响应式压缩。
//!
//! ## 新增功能（v2.0）
//! - 5级分阶段压缩（70%/80%/85%/90%/99%）
//! - 滑动窗口支持（500+消息保留50条）
//! - 保护工具类型列表
//! - 渐进式遮蔽和修剪
//!
//! 文件名称：compact.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::compact_summarize::{CompactSummarizeRuntime, format_messages_for_compact_prompt};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole, SessionId};
use std::collections::HashSet;
use std::sync::Arc;

/// TS time-based microcompact 使用的固定清理文本。
///
/// 旧实现和工具结果持久化层都依赖该文本识别已经清理过的工具结果。
pub const TOOL_RESULT_CLEARED_MESSAGE: &str = "[Old tool result content cleared]";

/// 可进行 microcompact 内容清理的工具名称列表。
///
/// 对齐 TS `services/compact/microCompact.ts` 中的 COMPACTABLE_TOOLS。只有这些
/// 工具产生的 tool_result 才能被内容清理；其它工具结果可能承载结构化状态或业务
/// 协议，不应被通用压缩器替换。
const MICROCOMPACTABLE_TOOLS: &[&str] = &[
    "Read",
    "Bash",
    "PowerShell",
    "Grep",
    "Glob",
    "WebSearch",
    "WebFetch",
    "Edit",
    "Write",
];

/// 压缩策略枚举。
///
/// 控制消息历史的压缩行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactStrategy {
    /// 截断旧消息（删除最旧的消息直到低于阈值）。
    Truncate,
    /// 摘要旧消息（提取关键信息生成结构化摘要）。
    Summarize,
    /// Snip 压缩（保留头部和尾部消息，删除中间部分）。
    Snip,
    /// 微压缩（从旧消息中移除 tool_result 内容）。
    Microcompact,
    /// 上下文折叠（分批删除旧消息）。
    ContextCollapse,
}

/// 上下文压缩器结构体。
///
/// 管理消息历史的压缩和优化。
/// 使用字符数/4 估算 token 数，保留最新的消息，截断最旧的。
#[derive(Clone)]
pub struct ContextCompactor {
    /// 压缩阈值（token 数估算）。
    threshold: usize,
    /// 保留的最近消息数。
    keep_recent: usize,
    /// 保留的头部消息数（用于 Snip 策略）。
    keep_head: usize,
    /// 压缩策略。
    strategy: CompactStrategy,
    /// 模型摘要运行时（Summarize 策略使用；None 时降级为本地拼接）。
    summarize_runtime: Option<Arc<dyn CompactSummarizeRuntime>>,
    /// 模型摘要使用的会话 ID。
    summarize_session_id: Option<SessionId>,
    /// 模型摘要使用的模型名称。
    summarize_model: Option<String>,
    /// 用户自定义压缩指令。
    summarize_custom_instructions: Option<String>,
    query_context_authority: Option<Arc<dyn crate::real_loop::QueryContextAuthority>>,
}

impl ContextCompactor {
    /// 创建上下文压缩器。
    ///
    /// # 参数
    /// - `threshold`: 压缩阈值（token 估算）
    /// - `keep_recent`: 保留的最近消息数
    /// `strategy` 是压缩策略。
    pub fn new(threshold: usize, keep_recent: usize, strategy: CompactStrategy) -> Self {
        Self {
            threshold,
            keep_recent,
            keep_head: 2,
            strategy,
            summarize_runtime: None,
            query_context_authority: None,
            summarize_session_id: None,
            summarize_model: None,
            summarize_custom_instructions: None,
        }
    }

    /// 创建带头部保留的上下文压缩器。
    ///
    /// `threshold` 是压缩阈值；`keep_recent` 是保留的最近消息数；
    /// `keep_head` 是保留的头部消息数；`strategy` 是压缩策略。
    pub fn with_head(
        threshold: usize,
        keep_recent: usize,
        keep_head: usize,
        strategy: CompactStrategy,
    ) -> Self {
        Self {
            threshold,
            keep_recent,
            keep_head,
            strategy,
            summarize_runtime: None,
            query_context_authority: None,
            summarize_session_id: None,
            summarize_model: None,
            summarize_custom_instructions: None,
        }
    }

    /// 注入模型摘要运行时。
    ///
    /// 注入后，`CompactStrategy::Summarize` 将调用模型 API 生成智能摘要，
    /// 而非仅做本地字符串拼接。未注入时 Summarize 策略降级为本地统计+片段预览。
    pub fn with_summarize_runtime(
        mut self,
        runtime: Arc<dyn CompactSummarizeRuntime>,
        session_id: SessionId,
        model: String,
    ) -> Self {
        self.summarize_runtime = Some(runtime);
        self.summarize_session_id = Some(session_id);
        self.summarize_model = Some(model);
        self
    }

    /// 设置自定义压缩指令（对齐 TS `/compact` 的 custom instructions）。
    pub fn with_custom_instructions(mut self, instructions: Option<String>) -> Self {
        self.summarize_custom_instructions = instructions;
        self
    }

    /// 检查是否需要压缩。
    ///
    /// `messages` 是当前消息列表；`current_tokens` 是当前 token 估算。
    /// 返回值为 `true` 表示需要压缩。
    pub fn needs_compact(&self, messages: &[Message], current_tokens: usize) -> bool {
        if messages.is_empty() {
            return false;
        }
        current_tokens > self.threshold
    }

    /// 执行压缩。
    ///
    /// `messages` 是待压缩的消息列表；返回值是压缩后的消息列表。
    /// 压缩会保留最新的 `keep_recent` 条消息，截断更旧的消息。
    /// 在截断边界插入一条系统标记消息。
    pub fn with_query_context_authority(
        mut self,
        authority: Arc<dyn crate::real_loop::QueryContextAuthority>,
    ) -> Self {
        self.query_context_authority = Some(authority);
        self
    }

    pub fn compact(&self, messages: Vec<Message>) -> Vec<Message> {
        crate::context_authority::transform(messages, |messages| self.compact_unchecked(messages))
    }

    fn compact_unchecked(&self, messages: Vec<Message>) -> Vec<Message> {
        if messages.is_empty() {
            return messages;
        }

        let total = messages.len();
        // Microcompact works on the contents of tool results, not only on the
        // number of messages. MCP calls commonly produce one or two very large
        // results, so a short history can still exceed the context budget.
        if total <= self.keep_recent && self.strategy != CompactStrategy::Microcompact {
            return messages;
        }

        match self.strategy {
            CompactStrategy::Truncate => self.truncate(messages),
            CompactStrategy::Summarize => self.summarize(messages),
            CompactStrategy::Snip => self.snip(messages),
            CompactStrategy::Microcompact => self.microcompact(messages),
            CompactStrategy::ContextCollapse => {
                let drain_count = total - self.keep_recent;
                self.context_collapse_unchecked(messages, drain_count)
            }
        }
    }

    /// 使用指定策略执行压缩。
    ///
    /// `messages` 是待压缩的消息列表；`strategy` 是压缩策略。
    /// 返回值是压缩后的消息列表。
    pub fn compact_with_strategy(
        &self,
        messages: Vec<Message>,
        strategy: CompactStrategy,
    ) -> Vec<Message> {
        crate::context_authority::transform(messages, |messages| {
            self.compact_with_strategy_unchecked(messages, strategy)
        })
    }

    fn compact_with_strategy_unchecked(
        &self,
        messages: Vec<Message>,
        strategy: CompactStrategy,
    ) -> Vec<Message> {
        if messages.is_empty() {
            return messages;
        }

        let total = messages.len();
        if total <= self.keep_recent && strategy != CompactStrategy::Microcompact {
            return messages;
        }

        match strategy {
            CompactStrategy::Truncate => self.truncate(messages),
            CompactStrategy::Summarize => self.summarize(messages),
            CompactStrategy::Snip => self.snip(messages),
            CompactStrategy::Microcompact => self.microcompact(messages),
            CompactStrategy::ContextCollapse => {
                let drain_count = total - self.keep_recent;
                self.context_collapse_unchecked(messages, drain_count)
            }
        }
    }

    /// 截断策略：删除旧消息，保留最新的。
    fn truncate(&self, messages: Vec<Message>) -> Vec<Message> {
        let total = messages.len();
        let start_index =
            adjust_start_to_preserve_tool_pairs(&messages, total - self.keep_recent, 0);
        if !messages[..start_index]
            .iter()
            .any(|message| message.role != MessageRole::System)
        {
            return messages;
        }
        let remove_count = start_index;
        let mut result = preserved_system_messages(&messages, start_index);
        let marker_index = result.len();
        result.extend(messages.iter().skip(start_index).cloned());
        // 在开头插入压缩标记
        result.insert(
            marker_index,
            Message::new(
                MessageRole::System,
                vec![ContentBlock::Text {
                    text: t_with_params(
                        "core.compact.truncated",
                        &[("count", &remove_count.to_string())],
                    ),
                }],
            ),
        );
        result
    }

    /// 摘要策略：对旧消息生成摘要并替换。
    ///
    /// 当注入了 `summarize_runtime` 时，调用模型 API 生成智能摘要；
    /// 否则降级为本地统计+片段预览（保持原有行为）。
    /// 保留最近的 `keep_recent` 条消息不变。
    fn summarize(&self, messages: Vec<Message>) -> Vec<Message> {
        if crate::context_authority::dependencies(&messages).is_err() {
            return messages;
        }
        if let Some(authority) = &self.query_context_authority {
            if authority.validate(&messages).is_err() {
                return messages;
            }
        } else if messages
            .iter()
            .any(|message| !message.skill_context.is_empty())
        {
            return messages;
        }
        // 如果有 runtime，尝试使用模型摘要
        if let (Some(runtime), Some(session_id), Some(model)) = (
            &self.summarize_runtime,
            &self.summarize_session_id,
            &self.summarize_model,
        ) {
            let (start_index, _) = compact_preservation_split(&messages, self.keep_recent);
            if !messages[..start_index]
                .iter()
                .any(|message| message.role != MessageRole::System)
            {
                return messages;
            }
            let old_messages: Vec<&Message> = messages
                .iter()
                .take(start_index)
                .filter(|message| message.role != MessageRole::System)
                .collect();
            let transcript = format_messages_for_compact_prompt(
                &old_messages.iter().cloned().cloned().collect::<Vec<_>>(),
            );

            // 尝试调用模型生成摘要
            if self
                .query_context_authority
                .as_ref()
                .is_some_and(|authority| authority.validate(&messages).is_err())
            {
                return messages;
            }
            let summary_result = runtime.summarize_text(
                session_id,
                model,
                &transcript,
                self.summarize_custom_instructions.as_deref(),
            );

            // 如果成功，使用 apply_model_compact_messages 替换旧消息
            if let Ok(summary_text) = summary_result {
                if !summary_text.trim().is_empty() {
                    let compacted =
                        crate::compact_summarize::apply_model_compact_messages_for_model(
                            model,
                            messages.clone(),
                            self.keep_recent,
                            &summary_text,
                            self.summarize_custom_instructions.as_deref(),
                        );
                    if let Ok(result) = compacted {
                        return result;
                    }
                    // 失败时降级到本地摘要
                    tracing::warn!("compact summarize apply failed; falling back to local summary");
                }
            } else if let Err(e) = summary_result {
                tracing::warn!(error = %e, "compact summarize model call failed; falling back to local summary");
            }
        }

        // 降级路径：本地统计+片段预览
        self.summarize_local(messages)
    }

    /// 本地摘要：提取旧消息中的关键信息（角色、内容摘要），生成压缩标记。
    fn summarize_local(&self, messages: Vec<Message>) -> Vec<Message> {
        let total = messages.len();
        let start_index =
            adjust_start_to_preserve_tool_pairs(&messages, total - self.keep_recent, 0);
        if !messages[..start_index]
            .iter()
            .any(|message| message.role != MessageRole::System)
        {
            return messages;
        }
        let remove_count = start_index;
        let old_messages: Vec<&Message> = messages
            .iter()
            .take(start_index)
            .filter(|message| message.role != MessageRole::System)
            .collect();

        // 统计旧消息的角色分布
        let user_count = old_messages
            .iter()
            .filter(|m| m.role == MessageRole::User)
            .count();
        let assistant_count = old_messages
            .iter()
            .filter(|m| m.role == MessageRole::Assistant)
            .count();
        let tool_count = old_messages
            .iter()
            .filter(|m| {
                m.content.iter().any(|b| {
                    matches!(
                        b,
                        ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
                    )
                })
            })
            .count();

        // 提取旧消息的前 50 字符作为摘要片段
        let mut snippets: Vec<String> = Vec::new();
        for msg in &old_messages {
            for block in &msg.content {
                if let ContentBlock::Text { text } = block {
                    let snippet: String = text.chars().take(50).collect();
                    if !snippet.trim().is_empty() {
                        snippets.push(format!("[{}] {}", msg.role_label(), snippet));
                    }
                    break; // 每条消息只取第一个文本块
                }
            }
        }

        // 构建摘要文本
        let mut summary_parts = vec![t_with_params(
            "core.compact.summaryLocal",
            &[
                ("count", &remove_count.to_string()),
                ("user_count", &user_count.to_string()),
                ("assistant_count", &assistant_count.to_string()),
                ("tool_count", &tool_count.to_string()),
            ],
        )];
        if !snippets.is_empty() {
            let preview_count = snippets.len().min(5);
            summary_parts.push(t("core.compact.keyContentPreview"));
            for s in snippets.iter().take(preview_count) {
                summary_parts.push(format!("  - {}", s));
            }
        }

        let mut result = preserved_system_messages(&messages, start_index);
        let marker_index = result.len();
        result.extend(messages.iter().skip(start_index).cloned());
        result.insert(
            marker_index,
            Message::new(
                MessageRole::System,
                vec![ContentBlock::Text {
                    text: summary_parts.join("\n"),
                }],
            ),
        );
        result
    }

    /// Snip 策略：保留头部和尾部消息，删除中间部分。
    ///
    /// 对齐旧实现中的 snip 逻辑，保留前 `keep_head` 条和后 `keep_recent` 条消息。
    fn snip(&self, messages: Vec<Message>) -> Vec<Message> {
        let total = messages.len();
        let head_count = self.keep_head.min(total);
        let tail_count = self.keep_recent.min(total - head_count);

        if head_count + tail_count >= total {
            return messages;
        }

        let tail_start =
            adjust_start_to_preserve_tool_pairs(&messages, total - tail_count, head_count);
        let removed_count = tail_start.saturating_sub(head_count);
        if !messages[head_count..tail_start]
            .iter()
            .any(|message| message.role != MessageRole::System)
        {
            return messages;
        }
        let mut result: Vec<Message> = Vec::with_capacity(head_count + (total - tail_start) + 1);

        // 保留头部消息
        for msg in messages.iter().take(head_count) {
            result.push(msg.clone());
        }

        for message in messages
            .iter()
            .skip(head_count)
            .take(tail_start.saturating_sub(head_count))
            .filter(|message| message.role == MessageRole::System)
        {
            result.push(message.clone());
        }

        // 插入压缩标记
        result.push(Message::new(
            MessageRole::System,
            vec![ContentBlock::Text {
                text: t_with_params(
                    "core.compact.snipped",
                    &[("count", &removed_count.to_string())],
                ),
            }],
        ));

        // 保留尾部消息
        for msg in messages.iter().skip(tail_start) {
            result.push(msg.clone());
        }

        result
    }

    /// 微压缩策略：从旧消息中移除 tool_result 内容。
    ///
    /// 对齐旧实现中的 time-based microcompact 核心逻辑：只清理可压缩工具的
    /// tool_result，并至少保留最近一个可压缩工具结果，避免模型完全失去最近工具上下文。
    fn microcompact(&self, messages: Vec<Message>) -> Vec<Message> {
        if messages.is_empty() {
            return messages;
        }

        // When the history is short but each result is large, retain only the
        // newest result. This is the case that previously bypassed compaction.
        let keep_recent_tool_results = if messages.len() <= self.keep_recent {
            1
        } else {
            self.keep_recent.max(1)
        };
        let clearable_tool_result_ids =
            collect_microcompact_tool_results_to_clear(&messages, keep_recent_tool_results);
        messages
            .into_iter()
            .map(|message| compact_message_tool_results(message, &clearable_tool_result_ids))
            .collect()
    }

    /// 上下文折叠策略：分批删除旧消息。
    ///
    /// 对齐旧实现中的 context collapse drain 逻辑。
    /// `drain_count` 是要删除的消息数。
    pub fn context_collapse(&self, messages: Vec<Message>, drain_count: usize) -> Vec<Message> {
        crate::context_authority::transform(messages, |messages| {
            self.context_collapse_unchecked(messages, drain_count)
        })
    }

    fn context_collapse_unchecked(
        &self,
        messages: Vec<Message>,
        drain_count: usize,
    ) -> Vec<Message> {
        if messages.is_empty() || drain_count == 0 {
            return messages;
        }

        let requested_drain_count = drain_count.min(messages.len());
        let drain_count = adjust_start_to_preserve_tool_pairs(&messages, requested_drain_count, 0);
        if drain_count == 0 {
            return messages;
        }
        if !messages[..drain_count]
            .iter()
            .any(|message| message.role != MessageRole::System)
        {
            return messages;
        }
        let mut result = preserved_system_messages(&messages, drain_count);
        let marker_index = result.len();
        result.extend(messages.iter().skip(drain_count).cloned());

        // 在开头插入折叠标记
        result.insert(
            marker_index,
            Message::new(
                MessageRole::System,
                vec![ContentBlock::Text {
                    text: t_with_params(
                        "core.compact.contextCollapse",
                        &[("drain_count", &drain_count.to_string())],
                    ),
                }],
            ),
        );

        result
    }

    /// 返回压缩阈值。
    pub fn threshold(&self) -> usize {
        self.threshold
    }

    /// 返回保留的最近消息数。
    pub fn keep_recent(&self) -> usize {
        self.keep_recent
    }

    /// 返回压缩策略。
    pub fn strategy(&self) -> CompactStrategy {
        self.strategy
    }
}

/// 估算消息的 token 数。
///
/// 使用字符数/4 作为简单估算。该函数不访问外部资源。
pub fn estimate_message_tokens(message: &Message) -> usize {
    let char_count: usize = message
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.len(),
            ContentBlock::ToolUse {
                name, input_json, ..
            } => name.len() + input_json.len(),
            ContentBlock::ToolResult { content, .. } => content.len(),
            ContentBlock::ToolResultBlocks { content, .. } => content
                .iter()
                .map(|block| match block {
                    poem_protocol::ToolResultContentBlock::Text { text } => text.len(),
                    poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                        tool_name.len() + 16
                    }
                    poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                        media_type.len() + 100
                    }
                })
                .sum(),
            ContentBlock::Image { media_type, .. } => media_type.len() + 100,
            ContentBlock::Thinking { thinking, .. } => thinking.len(),
            ContentBlock::Audio { media_type, .. } | ContentBlock::Document { media_type, .. } => {
                media_type.len() + 100
            }
        })
        .sum();
    (char_count / 4).max(1)
}

/// 估算消息列表的总 token 数。
pub fn estimate_messages_tokens(messages: &[Message]) -> usize {
    messages.iter().map(estimate_message_tokens).sum()
}

/// 收集应该清理的可压缩工具结果 ID。
///
/// `messages` 是完整消息列表；`keep_recent_tool_results` 是至少保留的最近可压缩
/// tool_use 数量。返回值按旧实现语义只包含可压缩工具的旧 tool_use_id。
fn collect_microcompact_tool_results_to_clear(
    messages: &[Message],
    keep_recent_tool_results: usize,
) -> std::collections::HashSet<String> {
    let mut compactable_ids = Vec::new();
    for message in messages {
        if message.role != MessageRole::Assistant {
            continue;
        }
        for block in &message.content {
            if let ContentBlock::ToolUse { id, name, .. } = block
                && is_microcompactable_tool(name)
            {
                compactable_ids.push(id.as_str().to_string());
            }
        }
    }

    let clear_count = compactable_ids
        .len()
        .saturating_sub(keep_recent_tool_results);
    compactable_ids.into_iter().take(clear_count).collect()
}

/// 调整保留窗口起点，避免切断 tool_use/tool_result 配对。
///
/// TS `sessionMemoryCompact.ts` 的 `adjustIndexToPreserveAPIInvariants()` 会从保留
/// 区间的所有 tool_result 反查缺失的 tool_use，并把起点向前扩展。Rust 协议消息当前
/// 没有旧 TS assistant `message.id` 字段，因此这里只移植可由协议结构精确表达的
/// tool_use/tool_result 配对保护。
/// 计算 `/compact` 与 `Summarize` 策略应丢弃的旧消息切分点。
///
/// 返回 `(start_index, remove_count)`：`messages[..start_index]` 交给模型摘要，
/// `messages[start_index..]` 原样保留。
fn preserved_system_messages(messages: &[Message], end_index: usize) -> Vec<Message> {
    messages
        .iter()
        .take(end_index)
        .filter(|message| message.role == MessageRole::System)
        .cloned()
        .collect()
}

pub fn compact_preservation_split(messages: &[Message], keep_recent: usize) -> (usize, usize) {
    let total = messages.len();
    if total <= keep_recent {
        return (0, 0);
    }
    let start_index =
        adjust_start_to_preserve_tool_pairs(messages, total.saturating_sub(keep_recent), 0);
    (start_index, start_index)
}

fn adjust_start_to_preserve_tool_pairs(
    messages: &[Message],
    start_index: usize,
    floor_index: usize,
) -> usize {
    if start_index == 0 || start_index >= messages.len() {
        return start_index;
    }

    let mut adjusted_index = start_index.max(floor_index);
    let all_tool_result_ids = collect_tool_result_ids(&messages[start_index..]);
    if all_tool_result_ids.is_empty() {
        return adjusted_index;
    }

    let tool_use_ids_in_kept_range = collect_tool_use_ids(&messages[adjusted_index..]);
    let mut needed_tool_use_ids: HashSet<String> = all_tool_result_ids
        .into_iter()
        .filter(|id| !tool_use_ids_in_kept_range.contains(id))
        .collect();

    let mut index = adjusted_index;
    while index > floor_index && !needed_tool_use_ids.is_empty() {
        index -= 1;
        if message_has_tool_use_with_ids(&messages[index], &needed_tool_use_ids) {
            adjusted_index = index;
            remove_message_tool_use_ids(&messages[index], &mut needed_tool_use_ids);
        }
    }

    adjusted_index
}

/// 收集消息区间中的 tool_result id。
fn collect_tool_result_ids(messages: &[Message]) -> Vec<String> {
    let mut ids = Vec::new();
    for message in messages {
        if message.role != MessageRole::User {
            continue;
        }
        for block in &message.content {
            match block {
                ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                    ids.push(tool_use_id.as_str().to_string());
                }
                _ => {}
            }
        }
    }
    ids
}

/// 收集消息区间中的 tool_use id。
fn collect_tool_use_ids(messages: &[Message]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for message in messages {
        if message.role != MessageRole::Assistant {
            continue;
        }
        for block in &message.content {
            if let ContentBlock::ToolUse { id, .. } = block {
                ids.insert(id.as_str().to_string());
            }
        }
    }
    ids
}

/// 判断消息是否包含指定 tool_use id。
fn message_has_tool_use_with_ids(message: &Message, ids: &HashSet<String>) -> bool {
    message.role == MessageRole::Assistant
        && message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolUse { id, .. } if ids.contains(id.as_str())),
        )
}

/// 从待查找集合中删除一条消息已经补齐的 tool_use id。
fn remove_message_tool_use_ids(message: &Message, ids: &mut HashSet<String>) {
    if message.role != MessageRole::Assistant {
        return;
    }
    for block in &message.content {
        if let ContentBlock::ToolUse { id, .. } = block {
            ids.remove(id.as_str());
        }
    }
}

/// 判断工具是否允许进行 microcompact 内容清理。
fn is_microcompactable_tool(name: &str) -> bool {
    MICROCOMPACTABLE_TOOLS.contains(&name)
}

/// 压缩消息中的指定 tool_result 内容。
///
/// `message` 是待压缩的消息；`clearable_tool_result_ids` 是允许清理的 tool_use_id。
/// 返回值只替换匹配 ID 且未清理过的 tool_result，替换文本与 TS 旧实现保持一致。
fn compact_message_tool_results(
    message: Message,
    clearable_tool_result_ids: &std::collections::HashSet<String>,
) -> Message {
    let has_tool_result = message.content.iter().any(|block| match block {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } => {
            clearable_tool_result_ids.contains(tool_use_id.as_str())
                && content != TOOL_RESULT_CLEARED_MESSAGE
        }
        ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
            clearable_tool_result_ids.contains(tool_use_id.as_str())
        }
        _ => false,
    });
    if !has_tool_result {
        return message;
    }

    let new_content: Vec<ContentBlock> = message
        .content
        .into_iter()
        .map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                if clearable_tool_result_ids.contains(tool_use_id.as_str())
                    && content != TOOL_RESULT_CLEARED_MESSAGE
                {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content: TOOL_RESULT_CLEARED_MESSAGE.to_string(),
                        is_error,
                    }
                } else {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    }
                }
            }
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => {
                if clearable_tool_result_ids.contains(tool_use_id.as_str()) {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content: TOOL_RESULT_CLEARED_MESSAGE.to_string(),
                        is_error,
                    }
                } else {
                    ContentBlock::ToolResultBlocks {
                        tool_use_id,
                        content,
                        is_error,
                    }
                }
            }
            other => other,
        })
        .collect();

    Message {
        role: message.role,
        content: new_content,
        is_meta: message.is_meta,
        cache_control: None,
        skill_context: message.skill_context,
    }
}

/// 响应式压缩：根据 token 差距计算需要删除的消息数。
///
/// `messages` 是待压缩的消息列表；`token_gap` 是需要释放的 token 数。
/// 返回值是压缩后的消息列表。
/// 从最旧的消息开始删除，直到估算释放足够的 token。
pub fn reactive_compact(messages: Vec<Message>, token_gap: usize) -> Vec<Message> {
    crate::context_authority::transform(messages, |messages| {
        reactive_compact_unchecked(messages, token_gap)
    })
}

fn reactive_compact_unchecked(messages: Vec<Message>, token_gap: usize) -> Vec<Message> {
    if messages.is_empty() || token_gap == 0 {
        return messages;
    }

    let mut removed_tokens = 0;
    let mut remove_count = 0;

    for message in &messages {
        if removed_tokens >= token_gap {
            break;
        }
        removed_tokens += estimate_message_tokens(message);
        remove_count += 1;
    }

    // 至少删除 1 条消息
    if remove_count == 0 {
        remove_count = 1;
    }

    // A large gap (often tool/system overhead on a fresh child) must never
    // consume the live task. Keep its entire subsequent tool conversation;
    // metadata and tool outputs are not replacement user instructions.
    let task_start = messages
        .iter()
        .rposition(|message| {
            message.role == MessageRole::User
                && !message.is_meta
                && message.content.iter().any(|block| match block {
                    ContentBlock::Text { text } => !text.trim().is_empty(),
                    ContentBlock::Image { .. }
                    | ContentBlock::Audio { .. }
                    | ContentBlock::Document { .. } => true,
                    _ => false,
                })
        })
        .or_else(|| {
            messages
                .iter()
                .rposition(|message| message.role == MessageRole::User)
        })
        .unwrap_or(messages.len() - 1);
    remove_count = adjust_start_to_preserve_tool_pairs(&messages, remove_count.min(task_start), 0);
    if remove_count == 0 {
        return messages;
    }
    if !messages[..remove_count]
        .iter()
        .any(|message| message.role != MessageRole::System)
    {
        return messages;
    }
    removed_tokens = messages
        .iter()
        .take(remove_count)
        .map(estimate_message_tokens)
        .sum();
    let mut result = preserved_system_messages(&messages, remove_count);
    let marker_index = result.len();
    result.extend(messages.iter().skip(remove_count).cloned());

    // 在开头插入压缩标记
    result.insert(
        marker_index,
        Message::new(
            MessageRole::System,
            vec![ContentBlock::Text {
                text: t_with_params(
                    "core.compact.reactiveCompact",
                    &[
                        ("remove_count", &remove_count.to_string()),
                        ("removed_tokens", &removed_tokens.to_string()),
                    ],
                ),
            }],
        ),
    );

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_text(text: &str) -> Message {
        Message::text(MessageRole::User, text.to_string())
    }

    fn make_tool_use(id: &str, name: &str) -> Message {
        use poem_protocol::ToolUseId;
        Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: ToolUseId::new(id).unwrap(),
                name: name.to_string(),
                input_json: "{}".to_string(),
            }],
        )
    }

    fn make_tool_result(id: &str, content: &str) -> Message {
        use poem_protocol::ToolUseId;
        Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new(id).unwrap(),
                content: content.to_string(),
                is_error: false,
            }],
        )
    }

    /// 校验空消息不需要压缩。
    #[test]
    fn needs_compact_empty_messages() {
        let compactor = ContextCompactor::new(100, 5, CompactStrategy::Truncate);
        assert!(!compactor.needs_compact(&[], 0));
    }

    /// 校验低于阈值不需要压缩。
    #[test]
    fn needs_compact_below_threshold() {
        let compactor = ContextCompactor::new(1000, 5, CompactStrategy::Truncate);
        let messages = vec![make_text("hello")];
        assert!(!compactor.needs_compact(&messages, 100));
    }

    /// 校验超过阈值需要压缩。
    #[test]
    fn needs_compact_above_threshold() {
        let compactor = ContextCompactor::new(100, 5, CompactStrategy::Truncate);
        let messages = vec![make_text("hello")];
        assert!(compactor.needs_compact(&messages, 200));
    }

    /// 校验截断策略保留最新消息。
    #[test]
    fn truncate_keeps_recent() {
        let compactor = ContextCompactor::new(100, 2, CompactStrategy::Truncate);
        let messages = vec![
            make_text("old1"),
            make_text("old2"),
            make_text("new1"),
            make_text("new2"),
        ];
        let result = compactor.compact(messages);
        // 2 kept + 1 marker
        assert_eq!(result.len(), 3);
        // 第一条是压缩标记
        assert_eq!(result[0].role, MessageRole::System);
        assert_eq!(result[1].role, MessageRole::User);
        assert_eq!(result[2].role, MessageRole::User);
    }

    /// 校验摘要策略保留最新消息并插入摘要标记。
    #[test]
    fn summarize_keeps_recent_with_marker() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Summarize);
        let messages = vec![make_text("old"), make_text("new")];
        let result = compactor.compact(messages);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].role, MessageRole::System);
    }

    /// 校验 Truncate 边界不会切断 TS API 要求配对的 tool_use/tool_result。
    #[test]
    fn truncate_expands_tail_to_preserve_tool_use_for_kept_tool_result() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Truncate);
        let messages = vec![
            make_text("old"),
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", "kept result"),
        ];

        let result = compactor.compact(messages);

        assert_eq!(result.len(), 3);
        assert_eq!(result[0].role, MessageRole::System);
        assert!(matches!(result[1].content[0], ContentBlock::ToolUse { .. }));
        assert!(matches!(
            result[2].content[0],
            ContentBlock::ToolResult { .. }
        ));
    }

    /// 校验 Summarize 边界不会切断 TS API 要求配对的 tool_use/tool_result。
    #[test]
    fn summarize_expands_tail_to_preserve_tool_use_for_kept_tool_result() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Summarize);
        let messages = vec![
            make_text("old"),
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", "kept result"),
        ];

        let result = compactor.compact(messages);

        assert_eq!(result.len(), 3);
        assert_eq!(result[0].role, MessageRole::System);
        assert!(matches!(result[1].content[0], ContentBlock::ToolUse { .. }));
        assert!(matches!(
            result[2].content[0],
            ContentBlock::ToolResult { .. }
        ));
    }

    /// 校验消息数不超过保留数时不压缩。
    #[test]
    fn compact_noop_when_within_keep_recent() {
        let compactor = ContextCompactor::new(100, 5, CompactStrategy::Truncate);
        let messages = vec![make_text("a"), make_text("b")];
        let result = compactor.compact(messages);
        assert_eq!(result.len(), 2);
    }

    /// 校验空消息压缩返回空。
    #[test]
    fn compact_empty_returns_empty() {
        let compactor = ContextCompactor::new(100, 5, CompactStrategy::Truncate);
        let result = compactor.compact(vec![]);
        assert!(result.is_empty());
    }

    /// 校验 token 估算。
    #[test]
    fn estimate_tokens_basic() {
        let msg = make_text("hello world");
        let tokens = estimate_message_tokens(&msg);
        assert!(tokens > 0);
        assert!(tokens <= 10);
    }

    /// 校验消息列表 token 估算。
    #[test]
    fn estimate_messages_tokens_sum() {
        let messages = vec![make_text("aaaa"), make_text("bbbb")];
        let total = estimate_messages_tokens(&messages);
        assert!(total > 0);
    }

    /// 校验 Snip 策略保留头部和尾部。
    #[test]
    fn snip_keeps_head_and_tail() {
        let compactor = ContextCompactor::with_head(100, 2, 1, CompactStrategy::Snip);
        let messages = vec![
            make_text("head"),
            make_text("mid1"),
            make_text("mid2"),
            make_text("tail1"),
            make_text("tail2"),
        ];
        let result = compactor.compact(messages);
        // head(1) + marker + tail(2) = 4
        assert_eq!(result.len(), 4);
        assert_eq!(result[0].role, MessageRole::User); // head
        assert_eq!(result[1].role, MessageRole::System); // marker
        assert_eq!(result[2].role, MessageRole::User); // tail1
        assert_eq!(result[3].role, MessageRole::User); // tail2
    }

    /// 校验 Snip 尾部边界不会切断 TS API 要求配对的 tool_use/tool_result。
    #[test]
    fn snip_expands_tail_to_preserve_tool_use_for_kept_tool_result() {
        let compactor = ContextCompactor::with_head(100, 1, 1, CompactStrategy::Snip);
        let messages = vec![
            Message::text(MessageRole::System, "head"),
            make_text("old middle"),
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", "tail result"),
        ];

        let result = compactor.compact(messages);

        assert_eq!(result.len(), 4);
        assert_eq!(result[0].text_content(), "head");
        assert_eq!(result[1].role, MessageRole::System);
        assert!(matches!(result[2].content[0], ContentBlock::ToolUse { .. }));
        assert!(matches!(
            result[3].content[0],
            ContentBlock::ToolResult { .. }
        ));
    }

    /// 校验 Microcompact 策略压缩可清理工具的旧 tool_result。
    #[test]
    fn microcompact_compresses_tool_results() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("tool-1", "Read"),
            make_tool_result("tool-1", "very long tool result content"),
            make_tool_use("tool-2", "Read"),
            make_tool_result("tool-2", "recent result"),
            make_text("recent"),
        ];
        let result = compactor.compact(messages);
        assert_eq!(result.len(), 5);
        // 第一条旧 tool_result 应该被压缩，最近一个可压缩工具结果应保留。
        if let ContentBlock::ToolResult { content, .. } = &result[1].content[0] {
            assert_eq!(content, TOOL_RESULT_CLEARED_MESSAGE);
        } else {
            panic!("expected ToolResult");
        }
        if let ContentBlock::ToolResult { content, .. } = &result[3].content[0] {
            assert_eq!(content, "recent result");
        } else {
            panic!("expected ToolResult");
        }
    }

    /// 校验 Microcompact 不会清理不可压缩工具的结果。
    #[test]
    fn microcompact_keeps_non_compactable_tool_results() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("task-1", "TaskCreate"),
            make_tool_result("task-1", "task metadata"),
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", "read output"),
            make_tool_use("read-2", "Read"),
            make_tool_result("read-2", "recent read output"),
            make_text("recent"),
        ];

        let result = compactor.compact(messages);

        if let ContentBlock::ToolResult { content, .. } = &result[1].content[0] {
            assert_eq!(content, "task metadata");
        } else {
            panic!("expected ToolResult");
        }
        if let ContentBlock::ToolResult { content, .. } = &result[3].content[0] {
            assert_eq!(content, TOOL_RESULT_CLEARED_MESSAGE);
        } else {
            panic!("expected ToolResult");
        }
    }

    /// 校验 Microcompact 至少保留最近一个可压缩工具结果。
    #[test]
    fn microcompact_keeps_latest_compactable_tool_result() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", "latest read output"),
            make_text("recent"),
        ];

        let result = compactor.compact(messages);

        if let ContentBlock::ToolResult { content, .. } = &result[1].content[0] {
            assert_eq!(content, "latest read output");
        } else {
            panic!("expected ToolResult");
        }
    }

    #[test]
    fn microcompact_handles_large_short_history() {
        let compactor = ContextCompactor::new(10, 10, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("read-1", "Read"),
            make_tool_result("read-1", &"old output ".repeat(200)),
            make_tool_use("read-2", "Read"),
            make_tool_result("read-2", "latest output"),
        ];

        let result = compactor.compact(messages);
        assert_eq!(result.len(), 4);
        assert!(matches!(
            &result[1].content[0],
            ContentBlock::ToolResult { content, .. } if content == TOOL_RESULT_CLEARED_MESSAGE
        ));
        assert!(matches!(
            &result[3].content[0],
            ContentBlock::ToolResult { content, .. } if content == "latest output"
        ));
    }

    /// 校验 Microcompact 按 TS clearSet 语义扫描所有消息，而不是按消息尾部边界保留。
    #[test]
    fn microcompact_clears_old_tool_result_even_in_recent_message_tail() {
        let compactor = ContextCompactor::new(100, 2, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("read-1", "Read"),
            make_tool_use("read-2", "Read"),
            make_tool_use("read-3", "Read"),
            make_tool_result("read-2", "new read output"),
            make_tool_result("read-1", "old read output"),
            make_tool_result("read-3", "newest read output"),
        ];

        let result = compactor.compact(messages);

        if let ContentBlock::ToolResult { content, .. } = &result[3].content[0] {
            assert_eq!(content, "new read output");
        } else {
            panic!("expected ToolResult");
        }
        if let ContentBlock::ToolResult { content, .. } = &result[4].content[0] {
            assert_eq!(content, TOOL_RESULT_CLEARED_MESSAGE);
        } else {
            panic!("expected ToolResult");
        }
        if let ContentBlock::ToolResult { content, .. } = &result[5].content[0] {
            assert_eq!(content, "newest read output");
        } else {
            panic!("expected ToolResult");
        }
    }

    /// 校验 Microcompact 按 TS 工具调用出现顺序保留最近 N 个，而不是按结果出现顺序保留。
    #[test]
    fn microcompact_keep_set_follows_tool_use_order_not_result_order() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Microcompact);
        let messages = vec![
            make_tool_use("read-1", "Read"),
            make_tool_use("read-2", "Read"),
            make_tool_result("read-2", "new read output"),
            make_tool_result("read-1", "old read output"),
        ];

        let result = compactor.compact(messages);

        if let ContentBlock::ToolResult { content, .. } = &result[2].content[0] {
            assert_eq!(content, "new read output");
        } else {
            panic!("expected ToolResult");
        }
        if let ContentBlock::ToolResult { content, .. } = &result[3].content[0] {
            assert_eq!(content, TOOL_RESULT_CLEARED_MESSAGE);
        } else {
            panic!("expected ToolResult");
        }
    }

    /// 校验 ContextCollapse 策略删除旧消息。
    #[test]
    fn context_collapse_removes_old() {
        let compactor = ContextCompactor::new(100, 2, CompactStrategy::ContextCollapse);
        let messages = vec![
            make_text("old1"),
            make_text("old2"),
            make_text("new1"),
            make_text("new2"),
        ];
        let result = compactor.compact(messages);
        // marker + 2 recent = 3
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].role, MessageRole::System); // marker
    }

    #[test]
    fn context_collapse_preserves_system_authority_and_tool_pairs_at_boundary() {
        let compactor = ContextCompactor::new(100, 2, CompactStrategy::ContextCollapse);
        let messages = vec![
            Message::text(MessageRole::System, "system authority"),
            make_text("old"),
            make_tool_use("boundary-tool", "Bash"),
            make_tool_result("boundary-tool", "result"),
            make_text("recent"),
        ];

        let result = compactor.compact(messages);

        assert_eq!(result[0].text_content(), "system authority");
        assert!(result.iter().any(|message| message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolUse { id, .. } if id.as_str() == "boundary-tool")
        )));
        assert!(result.iter().any(|message| message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id.as_str() == "boundary-tool")
        )));
    }

    /// 校验 reactive_compact 释放足够的 token。
    #[test]
    fn reactive_compact_frees_tokens() {
        let messages = vec![
            make_text("a".repeat(400).as_str()), // ~100 tokens
            make_text("b".repeat(400).as_str()), // ~100 tokens
            make_text("recent"),
        ];
        let result = reactive_compact(messages, 150);
        // 应该至少删除 1 条消息 + 1 marker
        assert!(result.len() <= 3);
        assert_eq!(result[0].role, MessageRole::System);
    }

    #[test]
    fn reactive_compact_preserves_system_authority_and_tool_pairs() {
        let messages = vec![
            Message::text(MessageRole::System, "system authority"),
            make_text(&"old".repeat(200)),
            make_tool_use("reactive-boundary", "Bash"),
            make_tool_result("reactive-boundary", "result"),
            make_text("recent"),
        ];

        let result = reactive_compact(messages, 155);

        assert_eq!(result[0].text_content(), "system authority");
        assert!(result.iter().any(|message| message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolUse { id, .. } if id.as_str() == "reactive-boundary")
        )));
        assert!(result.iter().any(|message| message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id.as_str() == "reactive-boundary")
        )));
    }

    /// 校验 reactive_compact 空消息返回空。
    #[test]
    fn reactive_compact_empty_returns_empty() {
        let result = reactive_compact(vec![], 100);
        assert!(result.is_empty());
    }

    /// 校验 reactive_compact 零差距返回原消息。
    #[test]
    fn reactive_compact_zero_gap_returns_original() {
        let messages = vec![make_text("test")];
        let result = reactive_compact(messages.clone(), 0);
        assert_eq!(result.len(), messages.len());
    }

    #[test]
    fn reactive_compact_never_erases_fresh_agent_task() {
        let task = make_text("Inspect the workspace and report actual findings");
        let messages = vec![
            Message::text(MessageRole::System, "agent instructions"),
            task.clone(),
        ];
        let result = reactive_compact(messages, usize::MAX);
        assert!(
            result.contains(&task),
            "an oversized budget gap must not erase the current task"
        );
        let request = poem_api::ModelRequest::new(
            poem_protocol::SessionId::new("compacted-child").unwrap(),
            "child-model",
            result,
        )
        .unwrap();
        let body = poem_api::formats::responses::build_responses_request(
            &request,
            &poem_api::provider::RealProviderConfig::default(),
        )
        .unwrap();
        assert!(
            body["input"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["content"][0]["text"] == task.text_content())
        );
    }

    #[test]
    fn reactive_compact_keeps_active_task_with_tools_and_metadata() {
        let task = make_text("Perform the current investigation");
        let call = make_tool_use("active-call", "Read");
        let output = make_tool_result("active-call", "file contents");
        let metadata = make_text("environment metadata").with_meta(true);
        let messages = vec![
            make_text("old task"),
            task.clone(),
            call.clone(),
            output.clone(),
            metadata.clone(),
        ];
        let result = reactive_compact(messages, usize::MAX);
        for message in [task, call, output, metadata] {
            assert!(result.contains(&message));
        }
        assert!(!result.iter().any(|m| m.text_content() == "old task"));
    }

    /// 校验 compact_with_strategy 使用指定策略。
    #[test]
    fn compact_with_strategy_uses_specified() {
        let compactor = ContextCompactor::new(100, 1, CompactStrategy::Truncate);
        let messages = vec![make_text("old"), make_text("new")];
        // 使用 Summarize 策略而不是默认的 Truncate
        let result = compactor.compact_with_strategy(messages, CompactStrategy::Summarize);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].role, MessageRole::System);
    }
}
