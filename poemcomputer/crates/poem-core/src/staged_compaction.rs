//! 分阶段上下文压缩（Staged Compaction）。
//!
//! 学习 OpenDev 的 compaction 模块，实现精细的 5 级阈值压缩策略：
//! - 70%: 警告日志，开始追踪
//! - 80%: 渐进式观察遮蔽 + 详细工具输出摘要
//! - 85%: 快速修剪旧工具输出（跳过 < 200 字符的小输出）
//! - 90%: 激进遮蔽 + 修剪
//! - 99%: 完整 LLM 压缩（摘要中间消息）
//!
//! ## 滑动窗口
//! 对于 500+ 消息的长会话，保留最近 50 条消息 + 压缩摘要。
//!
//! ## 保护工具类型
//! 以下工具类型的输出不会被修剪：
//! - skill / invoke_skill / present_plan
//! - read_file / web_screenshot / vlm
//!
//! 文件名称：staged_compaction.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::compact::compact_preservation_split;
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole};
use std::collections::HashSet;

/// 分阶段压缩阈值（占上下文窗口的比例）。
pub const STAGE_WARNING: f64 = 0.70;
pub const STAGE_MASK: f64 = 0.80;
pub const STAGE_PRUNE: f64 = 0.85;
pub const STAGE_AGGRESSIVE: f64 = 0.90;
pub const STAGE_COMPACT: f64 = 0.99;

/// Token 预算保护区域（最近工具输出）。
pub const PRUNE_PROTECTED_TOKENS: u64 = 40_000;

/// 工具输出摘要阈值（超过此长度才摘要）。
pub const TOOL_OUTPUT_SUMMARIZE_THRESHOLD: usize = 500;

/// 修剪最小长度阈值（小于此长度不修剪）。
pub const PRUNE_MIN_LENGTH: usize = 200;

/// 滑动窗口：保留的最近消息数。
pub const SLIDING_WINDOW_RECENT: usize = 50;

/// 滑动窗口激活阈值（消息数）。
pub const SLIDING_WINDOW_THRESHOLD: usize = 500;

/// 保护工具类型列表（这些工具的输出不会被修剪）。
pub const PROTECTED_TOOL_TYPES: &[&str] = &[
    "skill",
    "invoke_skill",
    "present_plan",
    "read_file",
    "Read",
    "web_screenshot",
    "vlm",
];

/// 优化级别（对应不同压缩阶段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OptimizationLevel {
    /// 无优化需要。
    None,
    /// 70%: 警告日志，开始追踪。
    Warning,
    /// 80%: 渐进式观察遮蔽。
    Mask,
    /// 85%: 快速修剪旧工具输出。
    Prune,
    /// 90%: 激进遮蔽 + 修剪。
    Aggressive,
    /// 99%: 完整 LLM 压缩。
    Compact,
}

impl OptimizationLevel {
    /// 根据使用比例计算优化级别。
    ///
    /// `usage_ratio` 是当前使用量 / 上下文窗口大小。
    pub fn from_usage_ratio(usage_ratio: f64) -> Self {
        if usage_ratio >= STAGE_COMPACT {
            Self::Compact
        } else if usage_ratio >= STAGE_AGGRESSIVE {
            Self::Aggressive
        } else if usage_ratio >= STAGE_PRUNE {
            Self::Prune
        } else if usage_ratio >= STAGE_MASK {
            Self::Mask
        } else if usage_ratio >= STAGE_WARNING {
            Self::Warning
        } else {
            Self::None
        }
    }

    /// 返回级别名称。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Warning => "warning",
            Self::Mask => "mask",
            Self::Prune => "prune",
            Self::Aggressive => "aggressive",
            Self::Compact => "compact",
        }
    }

    /// 返回对应的阈值比例。
    pub fn threshold(&self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Warning => STAGE_WARNING,
            Self::Mask => STAGE_MASK,
            Self::Prune => STAGE_PRUNE,
            Self::Aggressive => STAGE_AGGRESSIVE,
            Self::Compact => STAGE_COMPACT,
        }
    }
}

/// 压缩预览（用于 UI 显示压缩计划）。
#[derive(Debug, Clone)]
pub struct CompactionPreview {
    /// 当前优化级别。
    pub level: OptimizationLevel,
    /// 当前使用比例。
    pub usage_ratio: f64,
    /// 估算可释放的 token 数。
    pub estimated_tokens_to_free: u64,
    /// 将被修剪的消息数。
    pub messages_to_prune: usize,
    /// 将被摘要的工具输出数。
    pub tool_outputs_to_summarize: usize,
    /// 滑动窗口是否激活。
    pub sliding_window_active: bool,
}

/// 分阶段压缩执行器。
pub struct StagedCompactor {
    /// 上下文窗口大小（token）。
    context_window: u64,
    /// 是否启用滑动窗口。
    sliding_window_enabled: bool,
    /// 自定义保护工具类型。
    custom_protected_tools: HashSet<String>,
}

impl StagedCompactor {
    /// 创建新的分阶段压缩器。
    ///
    /// `context_window` 是模型的上下文窗口大小（如 200K for Claude）。
    pub fn new(context_window: u64) -> Self {
        Self {
            // 零大小的模型窗口是无效输入；将其限制，以便比率计算保持有限，
            // 且压缩仍然失败关闭。
            context_window: context_window.max(1),
            sliding_window_enabled: true,
            custom_protected_tools: HashSet::new(),
        }
    }

    /// 禁用滑动窗口。
    pub fn without_sliding_window(mut self) -> Self {
        self.sliding_window_enabled = false;
        self
    }

    /// 添加自定义保护工具类型。
    pub fn with_protected_tool(mut self, tool_name: impl Into<String>) -> Self {
        self.custom_protected_tools.insert(tool_name.into());
        self
    }

    /// 检查工具是否为保护类型。
    fn is_protected_tool(&self, tool_name: &str) -> bool {
        PROTECTED_TOOL_TYPES.contains(&tool_name) || self.custom_protected_tools.contains(tool_name)
    }

    /// 检查当前使用状态并返回优化级别。
    ///
    /// `current_tokens` 是当前上下文使用的 token 数。
    pub fn check_usage(&self, current_tokens: u64) -> OptimizationLevel {
        let ratio = current_tokens as f64 / self.context_window as f64;
        OptimizationLevel::from_usage_ratio(ratio)
    }

    /// 生成压缩预览。
    ///
    /// `messages` 是当前消息列表；`current_tokens` 是当前 token 数。
    pub fn preview(&self, messages: &[Message], current_tokens: u64) -> CompactionPreview {
        let level = self.check_usage(current_tokens);
        let usage_ratio = current_tokens as f64 / self.context_window as f64;

        // 计算滑动窗口状态
        let sliding_window_active =
            self.sliding_window_enabled && messages.len() >= SLIDING_WINDOW_THRESHOLD;

        // 估算可释放的 token
        let estimated_tokens_to_free = self.estimate_tokens_to_free(messages, level);

        // 计算将被修剪的消息数
        let messages_to_prune = if level >= OptimizationLevel::Prune {
            self.count_prunable_messages(messages)
        } else {
            0
        };

        // 计算将被摘要的工具输出数
        let tool_outputs_to_summarize = if level >= OptimizationLevel::Mask {
            self.count_summarizable_tool_outputs(messages)
        } else {
            0
        };

        CompactionPreview {
            level,
            usage_ratio,
            estimated_tokens_to_free,
            messages_to_prune,
            tool_outputs_to_summarize,
            sliding_window_active,
        }
    }

    /// 执行分阶段压缩。
    ///
    /// `messages` 是待压缩的消息列表；`level` 是优化级别。
    /// 返回压缩后的消息列表。
    pub fn compact(&self, messages: Vec<Message>, level: OptimizationLevel) -> Vec<Message> {
        crate::context_authority::transform(messages, |messages| {
            self.compact_unchecked(messages, level)
        })
    }

    fn compact_unchecked(&self, messages: Vec<Message>, level: OptimizationLevel) -> Vec<Message> {
        if messages.is_empty() || level == OptimizationLevel::None {
            return messages;
        }

        // 检查是否需要滑动窗口
        if self.sliding_window_enabled && messages.len() >= SLIDING_WINDOW_THRESHOLD {
            return self.apply_sliding_window(messages, level);
        }

        // 根据级别执行不同策略
        match level {
            OptimizationLevel::Warning => {
                // 仅记录警告，不执行压缩
                eprintln!(
                    "[staged-compaction] Warning: context at {:.1}% ({} / {})",
                    level.threshold() * 100.0,
                    self.estimate_messages_tokens(&messages),
                    self.context_window
                );
                messages
            }
            OptimizationLevel::Mask => self.apply_mask_strategy(messages),
            OptimizationLevel::Prune => self.apply_prune_strategy(messages, false),
            OptimizationLevel::Aggressive => self.apply_prune_strategy(messages, true),
            // 模型支持的摘要由运行时中的 ContextCompactor 拥有。
            // 当分阶段压缩器直接使用时，此回退必须仍然减少上下文。
            OptimizationLevel::Compact => self.apply_prune_strategy(messages, true),
            OptimizationLevel::None => messages,
        }
    }

    /// 应用滑动窗口策略。
    ///
    /// 保留最近 SLIDING_WINDOW_RECENT 条消息，并用摘要替换旧消息。
    fn apply_sliding_window(
        &self,
        messages: Vec<Message>,
        level: OptimizationLevel,
    ) -> Vec<Message> {
        let total = messages.len();
        if total <= SLIDING_WINDOW_RECENT {
            return messages;
        }

        // Keep tool_use/tool_result pairs intact at the retained boundary.
        let (recent_start, _) = compact_preservation_split(&messages, SLIDING_WINDOW_RECENT);

        // 先收集旧消息的内容用于摘要
        let old_messages_for_summary: Vec<&Message> = messages
            .iter()
            .take(recent_start)
            .filter(|message| message.role != MessageRole::System)
            .collect();
        let summary = self.generate_old_messages_summary(&old_messages_for_summary);

        // 系统指令是承载权限的输入，不是对话历史。
        // 逐字保留它们，而不是用有损的本地摘要替换。
        let preserved_system_messages: Vec<Message> = messages
            .iter()
            .take(recent_start)
            .filter(|message| message.role == MessageRole::System)
            .cloned()
            .collect();

        // 然后move messages获取recent部分
        let recent_messages: Vec<Message> = messages.into_iter().skip(recent_start).collect();

        // 构建结果：摘要 + 最近消息
        let mut result =
            Vec::with_capacity(preserved_system_messages.len() + (total - recent_start) + 1);
        result.extend(preserved_system_messages);
        result.push(Message::new(
            MessageRole::System,
            vec![ContentBlock::Text {
                text: t_with_params(
                    "core.compact.slidingWindow",
                    &[
                        ("count", &recent_start.to_string()),
                        ("summary", &summary),
                        ("level", &level.as_str()),
                    ],
                ),
            }],
        ));
        result.extend(recent_messages);

        result
    }

    /// 生成旧消息的摘要。
    fn generate_old_messages_summary(&self, messages: &[&Message]) -> String {
        let user_count = messages
            .iter()
            .filter(|m| m.role == MessageRole::User)
            .count();
        let assistant_count = messages
            .iter()
            .filter(|m| m.role == MessageRole::Assistant)
            .count();
        let tool_count = messages
            .iter()
            .filter(|m| {
                m.content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
            })
            .count();

        // 提取关键内容片段
        let mut snippets: Vec<String> = Vec::new();
        for msg in messages.iter().take(5) {
            for block in &msg.content {
                if let ContentBlock::Text { text } = block {
                    let snippet: String = text.chars().take(100).collect();
                    if !snippet.trim().is_empty() {
                        snippets.push(format!("[{}] {}", msg.role_label(), snippet));
                    }
                    break;
                }
            }
        }

        let mut summary = t_with_params(
            "core.compact.slidingWindowStats",
            &[
                ("user_count", &user_count.to_string()),
                ("assistant_count", &assistant_count.to_string()),
                ("tool_count", &tool_count.to_string()),
            ],
        );

        if !snippets.is_empty() {
            summary.push_str(&format!("\n{}\n", t("core.compact.keyContentPreview")));
            for s in snippets {
                summary.push_str(&format!("  {}\n", s));
            }
        }

        summary
    }

    /// 应用遮蔽策略（Mask 级别）。
    ///
    /// 渐进式遮蔽观察内容，摘要详细的工具输出。
    fn apply_mask_strategy(&self, messages: Vec<Message>) -> Vec<Message> {
        let protected_tool_use_ids = messages
            .iter()
            .flat_map(|message| message.content.iter())
            .filter_map(|block| match block {
                ContentBlock::ToolUse { id, name, .. } if self.is_protected_tool(name) => {
                    Some(id.as_str().to_string())
                }
                _ => None,
            })
            .collect::<HashSet<_>>();
        messages
            .into_iter()
            .map(|msg| self.mask_message_if_needed(msg, &protected_tool_use_ids))
            .collect()
    }

    /// 遮蔽单条消息（如果需要）。
    fn mask_message_if_needed(
        &self,
        message: Message,
        protected_tool_use_ids: &HashSet<String>,
    ) -> Message {
        let cache_control = message.cache_control.clone();
        // 遮蔽过长的工具结果
        let new_content: Vec<ContentBlock> = message
            .content
            .into_iter()
            .map(|block| {
                match block {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } => {
                        if content.chars().count() > TOOL_OUTPUT_SUMMARIZE_THRESHOLD
                            && !is_error
                            && !protected_tool_use_ids.contains(tool_use_id.as_str())
                        {
                            // 摘要长工具输出
                            let summarized = self.summarize_tool_output(&content);
                            ContentBlock::ToolResult {
                                tool_use_id,
                                content: summarized,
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
                        let rendered = render_tool_result_blocks(&content);
                        if rendered.chars().count() > TOOL_OUTPUT_SUMMARIZE_THRESHOLD
                            && !is_error
                            && !protected_tool_use_ids.contains(tool_use_id.as_str())
                        {
                            ContentBlock::ToolResult {
                                tool_use_id,
                                content: self.summarize_tool_output(&rendered),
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
                }
            })
            .collect();

        Message {
            role: message.role,
            content: new_content,
            is_meta: message.is_meta,
            cache_control,
            skill_context: message.skill_context,
        }
    }

    /// 摘要工具输出。
    fn summarize_tool_output(&self, content: &str) -> String {
        // 简化摘要：保留开头和结尾
        let len = content.chars().count();
        if len <= TOOL_OUTPUT_SUMMARIZE_THRESHOLD {
            return content.to_string();
        }

        let head_len = 200;
        let tail_len = 200;
        let head: String = content.chars().take(head_len).collect();
        let tail: String = content.chars().skip(len.saturating_sub(tail_len)).collect();

        format!(
            "{}\n... [内容已摘要，原始长度: {} 字符] ...\n{}",
            head, len, tail
        )
    }

    /// 应用修剪策略（Prune / Aggressive 级别）。
    ///
    /// 删除旧的、非保护的工具输出。
    fn apply_prune_strategy(&self, messages: Vec<Message>, aggressive: bool) -> Vec<Message> {
        let threshold = if aggressive {
            50 // 激进模式：更小的阈值
        } else {
            PRUNE_MIN_LENGTH
        };

        // 首先检查是否需要应用滑动窗口（对于长会话）
        if self.sliding_window_enabled && messages.len() >= SLIDING_WINDOW_THRESHOLD {
            return self.apply_sliding_window(messages, OptimizationLevel::Prune);
        }

        // 保护最新的 token 预算而不是任意消息数量。
        // 工具输出的变化范围达几个数量级，因此固定的 50 条消息后缀
        // 无法实现声明的 40K token 安全窗口。
        let protected_start = self.protected_suffix_start(&messages);
        let old_messages: Vec<&Message> = messages.iter().take(protected_start).collect();

        // 找出可以修剪的工具输出
        let pruneable_ids = self.collect_pruneable_tool_results(&old_messages, threshold);

        // 应用修剪
        messages
            .into_iter()
            .map(|msg| self.prune_message_tool_results(msg, &pruneable_ids))
            .collect()
    }

    /// 收集可以修剪的工具结果 ID。
    fn collect_pruneable_tool_results(
        &self,
        messages: &[&Message],
        min_length: usize,
    ) -> HashSet<String> {
        let mut pruneable = HashSet::new();

        for msg in messages {
            if msg.role != MessageRole::Assistant {
                continue;
            }
            for block in &msg.content {
                if let ContentBlock::ToolUse { id, name, .. } = block
                    && !self.is_protected_tool(name)
                {
                    // 查找对应的 tool_result
                    for m2 in messages {
                        if m2.role != MessageRole::User {
                            continue;
                        }
                        for b2 in &m2.content {
                            match b2 {
                                ContentBlock::ToolResult {
                                    tool_use_id,
                                    content,
                                    is_error,
                                } if tool_use_id.as_str() == id.as_str()
                                    && content.chars().count() >= min_length
                                    && !is_error =>
                                {
                                    pruneable.insert(id.as_str().to_string());
                                }
                                ContentBlock::ToolResultBlocks {
                                    tool_use_id,
                                    content,
                                    is_error,
                                } if tool_use_id.as_str() == id.as_str()
                                    && tool_result_blocks_chars(content) >= min_length
                                    && !is_error =>
                                {
                                    pruneable.insert(id.as_str().to_string());
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }

        pruneable
    }

    /// 修剪消息中的工具结果。
    fn prune_message_tool_results(
        &self,
        message: Message,
        pruneable_ids: &HashSet<String>,
    ) -> Message {
        let has_pruneable = message.content.iter().any(|block| match block {
            ContentBlock::ToolResult { tool_use_id, .. }
            | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                pruneable_ids.contains(tool_use_id.as_str())
            }
            _ => false,
        });

        if !has_pruneable {
            return message;
        }

        let cache_control = message.cache_control.clone();
        let new_content: Vec<ContentBlock> = message
            .content
            .into_iter()
            .map(|block| match block {
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    if pruneable_ids.contains(tool_use_id.as_str()) {
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content: "[Tool output pruned by staged compaction]".to_string(),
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
                    if pruneable_ids.contains(tool_use_id.as_str()) {
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content: "[Tool output pruned by staged compaction]".to_string(),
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
            cache_control,
            skill_context: message.skill_context,
        }
    }

    /// 估算可释放的 token 数。
    fn estimate_tokens_to_free(&self, messages: &[Message], level: OptimizationLevel) -> u64 {
        let current_tokens = self.estimate_messages_tokens(messages);

        // 目标：将 token 降到下一级别的阈值
        let target_ratio = match level {
            OptimizationLevel::Compact => STAGE_AGGRESSIVE,
            OptimizationLevel::Aggressive => STAGE_PRUNE,
            OptimizationLevel::Prune => STAGE_MASK,
            OptimizationLevel::Mask => STAGE_WARNING,
            OptimizationLevel::Warning | OptimizationLevel::None => 0.0,
        };

        let target_tokens = (self.context_window as f64 * target_ratio) as u64;
        current_tokens.saturating_sub(target_tokens)
    }

    fn protected_suffix_start(&self, messages: &[Message]) -> usize {
        let mut protected_tokens = 0u64;
        let mut start = messages.len();
        for (index, message) in messages.iter().enumerate().rev() {
            start = index;
            protected_tokens =
                protected_tokens.saturating_add(self.estimate_message_tokens(message));
            if protected_tokens >= PRUNE_PROTECTED_TOKENS {
                break;
            }
        }
        start
    }

    /// 估算消息的 token 数。
    fn estimate_messages_tokens(&self, messages: &[Message]) -> u64 {
        messages
            .iter()
            .map(|m| self.estimate_message_tokens(m))
            .sum()
    }

    /// 估算单条消息的 token 数（简化算法）。
    fn estimate_message_tokens(&self, message: &Message) -> u64 {
        let char_count: usize = message
            .content
            .iter()
            .map(|block| match block {
                ContentBlock::Text { text } => text.chars().count(),
                ContentBlock::ToolUse {
                    name, input_json, ..
                } => name.chars().count() + input_json.chars().count(),
                ContentBlock::ToolResult { content, .. } => content.chars().count(),
                ContentBlock::ToolResultBlocks { content, .. } => content
                    .iter()
                    .map(|b| match b {
                        poem_protocol::ToolResultContentBlock::Text { text } => {
                            text.chars().count()
                        }
                        poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                            tool_name.chars().count() + 16
                        }
                        poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                            media_type.chars().count() + 100
                        }
                    })
                    .sum(),
                ContentBlock::Image { media_type, .. } => media_type.chars().count() + 100,
                ContentBlock::Thinking { thinking, .. } => thinking.chars().count(),
                ContentBlock::Audio { media_type, .. }
                | ContentBlock::Document { media_type, .. } => media_type.chars().count() + 100,
            })
            .sum();
        (char_count / 4).max(1) as u64
    }

    /// 计算可修剪的消息数。
    fn count_prunable_messages(&self, messages: &[Message]) -> usize {
        // 保留最近 SLIDING_WINDOW_RECENT 条，其余可修剪
        messages.len().saturating_sub(SLIDING_WINDOW_RECENT)
    }

    /// 计算可摘要的工具输出数。
    fn count_summarizable_tool_outputs(&self, messages: &[Message]) -> usize {
        let mut count = 0;
        for msg in messages {
            if msg.role != MessageRole::User {
                continue;
            }
            for block in &msg.content {
                match block {
                    ContentBlock::ToolResult {
                        content, is_error, ..
                    } if content.chars().count() > TOOL_OUTPUT_SUMMARIZE_THRESHOLD && !is_error => {
                        count += 1;
                    }
                    ContentBlock::ToolResultBlocks {
                        content, is_error, ..
                    } if tool_result_blocks_chars(content) > TOOL_OUTPUT_SUMMARIZE_THRESHOLD
                        && !is_error =>
                    {
                        count += 1;
                    }
                    _ => {}
                }
            }
        }
        count
    }
}

fn tool_result_blocks_chars(blocks: &[poem_protocol::ToolResultContentBlock]) -> usize {
    blocks
        .iter()
        .map(|block| match block {
            poem_protocol::ToolResultContentBlock::Text { text } => text.chars().count(),
            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                tool_name.chars().count() + 16
            }
            poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                media_type.chars().count() + 100
            }
        })
        .sum()
}

fn render_tool_result_blocks(blocks: &[poem_protocol::ToolResultContentBlock]) -> String {
    blocks
        .iter()
        .map(|block| match block {
            poem_protocol::ToolResultContentBlock::Text { text } => text.clone(),
            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                format!("[tool_reference: {tool_name}]")
            }
            poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                format!("[image: {media_type}; binary data omitted]")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Default for StagedCompactor {
    fn default() -> Self {
        Self::new(200_000) // 默认 200K 上下文窗口
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_text(role: MessageRole, text: &str) -> Message {
        Message::text(role, text.to_string())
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

    #[test]
    fn optimization_level_from_ratio() {
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.5),
            OptimizationLevel::None
        );
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.71),
            OptimizationLevel::Warning
        );
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.81),
            OptimizationLevel::Mask
        );
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.86),
            OptimizationLevel::Prune
        );
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.91),
            OptimizationLevel::Aggressive
        );
        assert_eq!(
            OptimizationLevel::from_usage_ratio(0.995),
            OptimizationLevel::Compact
        );
    }

    #[test]
    fn check_usage_returns_correct_level() {
        let compactor = StagedCompactor::new(200_000);

        assert_eq!(compactor.check_usage(100_000), OptimizationLevel::None);
        assert_eq!(compactor.check_usage(140_000), OptimizationLevel::Warning);
        assert_eq!(compactor.check_usage(160_000), OptimizationLevel::Mask);
        assert_eq!(compactor.check_usage(170_000), OptimizationLevel::Prune);
        assert_eq!(
            compactor.check_usage(180_000),
            OptimizationLevel::Aggressive
        );
        assert_eq!(compactor.check_usage(198_000), OptimizationLevel::Compact);
    }

    #[test]
    fn zero_context_window_is_clamped_instead_of_producing_non_finite_ratio() {
        let compactor = StagedCompactor::new(0);
        assert_eq!(compactor.check_usage(0), OptimizationLevel::None);
        assert_eq!(compactor.check_usage(1), OptimizationLevel::Compact);
    }

    #[test]
    fn preview_calculates_tokens_correctly() {
        let compactor = StagedCompactor::new(200_000);
        let messages: Vec<Message> = (0..100)
            .map(|i| make_text(MessageRole::User, &format!("Message {}", i)))
            .collect();

        let preview = compactor.preview(&messages, 180_000);

        assert_eq!(preview.level, OptimizationLevel::Aggressive);
        assert!((preview.usage_ratio - 0.9).abs() < f64::EPSILON);
    }

    #[test]
    fn sliding_window_activates_for_long_sessions() {
        let compactor = StagedCompactor::new(200_000);
        let messages: Vec<Message> = (0..600)
            .map(|i| make_text(MessageRole::User, &format!("Message {}", i)))
            .collect();

        let preview = compactor.preview(&messages, 160_000);

        assert!(preview.sliding_window_active);
    }

    #[test]
    fn sliding_window_preserves_recent_messages() {
        let compactor = StagedCompactor::new(200_000);
        let messages: Vec<Message> = (0..600)
            .map(|i| make_text(MessageRole::User, &format!("Message {}", i)))
            .collect();

        let result = compactor.compact(messages.clone(), OptimizationLevel::Mask);

        // 滑动窗口后：摘要消息 + 最近 50 条
        assert_eq!(result.len(), SLIDING_WINDOW_RECENT + 1);
        assert_eq!(result[0].role, MessageRole::System);
    }

    #[test]
    fn mask_strategy_summarizes_long_tool_outputs() {
        let compactor = StagedCompactor::new(200_000);
        let long_content = "x".repeat(1000);
        let messages = vec![
            make_tool_result("tool-1", &long_content),
            make_tool_result("tool-2", "short"),
        ];

        let result = compactor.compact(messages, OptimizationLevel::Mask);

        // 长输出应该被摘要
        if let ContentBlock::ToolResult { content, .. } = &result[0].content[0] {
            assert!(content.len() < long_content.len());
            assert!(content.contains("内容已摘要"));
        }
    }

    #[test]
    fn mask_strategy_handles_structured_tool_result_blocks() {
        let compactor = StagedCompactor::new(200_000);
        let message = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResultBlocks {
                tool_use_id: poem_protocol::ToolUseId::new("structured-result").unwrap(),
                content: vec![poem_protocol::ToolResultContentBlock::Text {
                    text: "x".repeat(1_000),
                }],
                is_error: false,
            }],
        );

        let result = compactor.compact(vec![message], OptimizationLevel::Mask);

        assert!(matches!(
            result[0].content.as_slice(),
            [ContentBlock::ToolResult { content, .. }]
                if content.contains("内容已摘要") && content.len() < 1_000
        ));
    }

    #[test]
    fn prune_strategy_removes_old_outputs() {
        let compactor = StagedCompactor::new(200_000);

        // 创建足够多的消息以触发修剪
        let messages: Vec<Message> = (0..30)
            .flat_map(|i| {
                let id = format!("tool-{i}");
                [
                    Message::new(
                        MessageRole::Assistant,
                        vec![ContentBlock::ToolUse {
                            id: poem_protocol::ToolUseId::new(id.clone()).unwrap(),
                            name: "Bash".to_string(),
                            input_json: "{}".to_string(),
                        }],
                    ),
                    make_tool_result(&id, &"content".repeat(1000)),
                ]
            })
            .collect();

        let result = compactor.compact(messages, OptimizationLevel::Prune);

        assert_eq!(result.len(), 60);
        assert!(result.iter().any(|message| message.content.iter().any(|block| {
            matches!(block, ContentBlock::ToolResult { content, .. } if content == "[Tool output pruned by staged compaction]")
        })));
    }

    #[test]
    fn protected_tools_not_pruned() {
        let compactor = StagedCompactor::new(200_000);
        let long_content = "x".repeat(1000);

        // Read 是保护工具，不应该被修剪
        let messages = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: poem_protocol::ToolUseId::new("read-1").unwrap(),
                    name: "Read".to_string(),
                    input_json: "{}".to_string(),
                }],
            ),
            make_tool_result("read-1", &long_content),
        ];

        let result = compactor.compact(messages.clone(), OptimizationLevel::Prune);

        // Read 工具结果应该保留
        let ContentBlock::ToolResult { content, .. } = &result[1].content[0] else {
            panic!("protected Read result changed block type");
        };
        assert_eq!(content, &long_content);
    }

    #[test]
    fn custom_protected_tools() {
        let compactor = StagedCompactor::new(200_000).with_protected_tool("MyCustomTool");

        assert!(compactor.is_protected_tool("MyCustomTool"));
        assert!(!compactor.is_protected_tool("UnknownTool"));
    }

    #[test]
    fn warning_level_logs_but_no_compression() {
        let compactor = StagedCompactor::new(200_000);
        let messages = vec![
            make_text(MessageRole::User, "test"),
            make_text(MessageRole::Assistant, "response"),
        ];

        let result = compactor.compact(messages.clone(), OptimizationLevel::Warning);

        // Warning 级别不执行压缩
        assert_eq!(result.len(), messages.len());
    }

    #[test]
    fn empty_messages_returns_empty() {
        let compactor = StagedCompactor::new(200_000);
        let result = compactor.compact(vec![], OptimizationLevel::Aggressive);
        assert!(result.is_empty());
    }

    #[test]
    fn none_level_returns_original() {
        let compactor = StagedCompactor::new(200_000);
        let messages = vec![make_text(MessageRole::User, "test")];
        let result = compactor.compact(messages.clone(), OptimizationLevel::None);
        assert_eq!(result, messages);
    }
}
