//! 上下文压缩服务。
//!
//! 本模块对齐 TS `services/compact/`，提供上下文压缩功能。
//!
//! 设计原则：
//! - **按模型动态上下文窗口**：不再硬编码 200K，支持 200K/1M 等不同窗口
//! - **阈值自动调整**：根据上下文窗口大小计算触发阈值

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};

// ─── Context Window ──────────────────────────────────────────────────────────

/// 模型上下文窗口大小常量。
pub const CONTEXT_WINDOW_200K: u64 = 200_000;
pub const CONTEXT_WINDOW_1M: u64 = 1_000_000;

/// 默认上下文窗口（用于未知模型）。
pub const DEFAULT_CONTEXT_WINDOW: u64 = CONTEXT_WINDOW_200K;

/// 根据模型 ID 获取上下文窗口大小。
///
/// 参考 TS utils/model/model.ts 的 context_window 配置。
/// 与 poem-utils/model_registry.rs 的实现保持一致。
pub fn get_context_window_for_model(model_id: &str) -> u64 {
    // 检查 [1m] 后缀
    if model_id.ends_with("[1m]") || model_id.contains("-1m") {
        return CONTEXT_WINDOW_1M;
    }

    // 检查模型名称中的 1m 标识
    let lower = model_id.to_lowercase();
    if lower.contains("opus-4") && lower.contains("1m") {
        return CONTEXT_WINDOW_1M;
    }

    // 默认所有模型 200K
    DEFAULT_CONTEXT_WINDOW
}

// ─── Compact Strategy ────────────────────────────────────────────────────────

/// 压缩策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompactStrategy {
    /// 保留最近的消息。
    KeepRecent,
    /// 基于重要性保留。
    ImportanceBased,
    /// 摘要压缩。
    Summarize,
    /// 微压缩（仅移除冗余）。
    MicroCompact,
    /// 自适应（根据上下文自动选择）。
    Adaptive,
}

// ─── Message Importance ──────────────────────────────────────────────────────

/// 消息重要性。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MessageImportance {
    /// 低（系统消息、日志）。
    Low,
    /// 普通（一般对话）。
    Normal,
    /// 高（包含工具调用）。
    High,
    /// 关键（错误、用户指令）。
    Critical,
}

/// 带元数据的消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactableMessage {
    /// 消息内容。
    pub content: String,
    /// 角色（user/assistant/system）。
    pub role: String,
    /// 重要性。
    pub importance: MessageImportance,
    /// Token 估算数。
    pub estimated_tokens: u64,
    /// 是否包含工具调用。
    pub has_tool_use: bool,
    /// 是否是错误消息。
    pub is_error: bool,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

// ─── Compact Config ──────────────────────────────────────────────────────────

/// 压缩配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactConfig {
    /// 是否启用自动压缩。
    pub auto_compact: bool,
    /// 触发压缩的 token 阈值比例（相对于上下文窗口）。
    /// 例如 0.8 表示达到 80% 上下文窗口时触发压缩。
    pub threshold_ratio: f64,
    /// 压缩后保留的最大消息数。
    pub max_messages_after_compact: usize,
    /// 是否使用微压缩。
    pub micro_compact: bool,
    /// 压缩策略。
    pub strategy: CompactStrategy,
    /// 保留最近 N 条消息。
    pub keep_recent_count: usize,
    /// 当前模型 ID（用于动态上下文窗口）。
    pub model_id: Option<String>,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            auto_compact: true,
            threshold_ratio: 0.8,
            max_messages_after_compact: 50,
            micro_compact: false,
            strategy: CompactStrategy::Adaptive,
            keep_recent_count: 10,
            model_id: None,
        }
    }
}

impl CompactConfig {
    /// 创建针对特定模型的配置。
    ///
    /// 自动根据模型 ID 设置上下文窗口相关的阈值。
    pub fn for_model(model_id: &str) -> Self {
        Self {
            auto_compact: true,
            threshold_ratio: 0.8,
            max_messages_after_compact: 50,
            micro_compact: false,
            strategy: CompactStrategy::Adaptive,
            keep_recent_count: 10,
            model_id: Some(model_id.to_string()),
        }
    }

    /// 获取当前上下文窗口大小。
    pub fn context_window(&self) -> u64 {
        if let Some(model_id) = &self.model_id {
            get_context_window_for_model(model_id)
        } else {
            DEFAULT_CONTEXT_WINDOW
        }
    }

    /// 获取实际 token 阈值（基于上下文窗口和阈值比例）。
    pub fn token_threshold(&self) -> u64 {
        let window = self.context_window();
        (window as f64 * self.threshold_ratio) as u64
    }

    /// 设置模型 ID（动态更新上下文窗口）。
    pub fn with_model(mut self, model_id: &str) -> Self {
        self.model_id = Some(model_id.to_string());
        self
    }

    /// 设置阈值比例。
    pub fn with_threshold_ratio(mut self, ratio: f64) -> Self {
        self.threshold_ratio = ratio.clamp(0.5, 0.95);
        self
    }
}

// ─── Compact Result ──────────────────────────────────────────────────────────

/// 压缩结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactResult {
    /// 压缩前的消息数。
    pub messages_before: usize,
    /// 压缩后的消息数。
    pub messages_after: usize,
    /// 压缩前的 token 数。
    pub tokens_before: u64,
    /// 压缩后的 token 数。
    pub tokens_after: u64,
    /// 使用的策略。
    pub strategy_used: CompactStrategy,
    /// 是否使用了微压缩。
    pub micro_compact: bool,
    /// 移除的消息数。
    pub messages_removed: usize,
    /// 保留的关键消息数。
    pub critical_kept: usize,
}

// ─── Compact Warning ─────────────────────────────────────────────────────────

/// 压缩警告类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompactWarning {
    /// 接近上下文限制。
    ApproachingLimit { current_tokens: u64, limit: u64 },
    /// 已超过限制。
    ExceededLimit { current_tokens: u64, limit: u64 },
    /// 压缩失败。
    CompactionFailed { reason: String },
    /// 需要用户确认。
    RequiresConfirmation { estimated_reduction: u64 },
}

// ─── Compact Service ─────────────────────────────────────────────────────────

/// 压缩服务。
#[derive(Debug)]
pub struct CompactService {
    /// 配置。
    config: CompactConfig,
    /// 上次压缩结果。
    last_result: Option<CompactResult>,
    /// 压缩历史。
    history: Vec<CompactResult>,
    /// 当前警告。
    warnings: Vec<CompactWarning>,
}

impl CompactService {
    /// 创建压缩服务。
    pub fn new(config: CompactConfig) -> Self {
        Self {
            config,
            last_result: None,
            history: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// 为特定模型创建压缩服务。
    pub fn for_model(model_id: &str) -> Self {
        Self::new(CompactConfig::for_model(model_id))
    }

    /// 判断是否需要压缩。
    pub fn should_compact(&self, current_tokens: u64) -> bool {
        self.config.auto_compact && current_tokens >= self.config.token_threshold()
    }

    /// 获取压缩警告。
    pub fn check_warnings(&mut self, current_tokens: u64) -> &[CompactWarning] {
        self.warnings.clear();

        let threshold = self.config.token_threshold();
        let window = self.config.context_window();

        if current_tokens >= window {
            self.warnings.push(CompactWarning::ExceededLimit {
                current_tokens,
                limit: window,
            });
        } else if current_tokens >= threshold {
            self.warnings.push(CompactWarning::ApproachingLimit {
                current_tokens,
                limit: window,
            });
        }

        &self.warnings
    }

    /// 执行压缩。
    pub fn compact(&mut self, messages: &[CompactableMessage]) -> CompactResult {
        let tokens_before: u64 = messages.iter().map(|m| m.estimated_tokens).sum();
        let messages_before = messages.len();

        let strategy = if self.config.strategy == CompactStrategy::Adaptive {
            self.choose_strategy(messages, tokens_before)
        } else {
            self.config.strategy.clone()
        };

        let kept = match strategy {
            CompactStrategy::KeepRecent => self.compact_keep_recent(messages),
            CompactStrategy::ImportanceBased => self.compact_by_importance(messages),
            CompactStrategy::Summarize => self.compact_summarize(messages),
            CompactStrategy::MicroCompact => self.compact_micro(messages),
            CompactStrategy::Adaptive => self.compact_keep_recent(messages), // fallback
        };

        let tokens_after: u64 = kept.iter().map(|m| m.estimated_tokens).sum();
        let critical_kept = kept
            .iter()
            .filter(|m| m.importance == MessageImportance::Critical)
            .count();

        let result = CompactResult {
            messages_before,
            messages_after: kept.len(),
            tokens_before,
            tokens_after,
            strategy_used: strategy,
            micro_compact: self.config.micro_compact,
            messages_removed: messages_before - kept.len(),
            critical_kept,
        };

        self.last_result = Some(result.clone());
        self.history.push(result.clone());
        result
    }

    /// 选择压缩策略。
    fn choose_strategy(&self, messages: &[CompactableMessage], tokens: u64) -> CompactStrategy {
        let error_ratio =
            messages.iter().filter(|m| m.is_error).count() as f64 / messages.len().max(1) as f64;
        let tool_ratio = messages.iter().filter(|m| m.has_tool_use).count() as f64
            / messages.len().max(1) as f64;

        // 如果错误多，保留最近
        if error_ratio > 0.1 {
            return CompactStrategy::KeepRecent;
        }

        // 如果工具调用多，基于重要性
        if tool_ratio > 0.3 {
            return CompactStrategy::ImportanceBased;
        }

        // 如果接近限制，摘要压缩
        let threshold = self.config.token_threshold();
        if tokens > threshold * 2 {
            return CompactStrategy::Summarize;
        }

        CompactStrategy::KeepRecent
    }

    /// 保留最近的消息。
    fn compact_keep_recent(&self, messages: &[CompactableMessage]) -> Vec<CompactableMessage> {
        let keep_count = self.config.keep_recent_count.min(messages.len());
        let skip = messages.len().saturating_sub(keep_count);

        let mut result: Vec<CompactableMessage> = Vec::new();

        // 始终保留关键消息
        for msg in messages.iter().take(skip) {
            if msg.importance == MessageImportance::Critical || msg.is_error {
                result.push(msg.clone());
            }
        }

        // 保留最近的消息
        for msg in messages.iter().skip(skip) {
            result.push(msg.clone());
        }

        result
    }

    /// 基于重要性压缩。
    fn compact_by_importance(&self, messages: &[CompactableMessage]) -> Vec<CompactableMessage> {
        let mut sorted: Vec<(usize, &CompactableMessage)> = messages.iter().enumerate().collect();
        sorted.sort_by(|a, b| b.1.importance.cmp(&a.1.importance));

        let keep_count = self.config.max_messages_after_compact.min(messages.len());
        let mut indices: Vec<usize> = sorted.iter().take(keep_count).map(|(i, _)| *i).collect();
        indices.sort();

        indices
            .iter()
            .filter_map(|i| messages.get(*i))
            .cloned()
            .collect()
    }

    /// 摘要压缩。
    ///
    /// 保留首尾消息，对中间部分生成结构化摘要。
    /// 统计角色分布、工具调用次数和错误数，提取关键内容片段。
    fn compact_summarize(&self, messages: &[CompactableMessage]) -> Vec<CompactableMessage> {
        let keep_recent = self.config.keep_recent_count.min(messages.len());
        let skip = messages.len().saturating_sub(keep_recent);

        let mut result = Vec::new();

        // 保留开头的系统消息
        for msg in messages.iter().take(3) {
            if msg.role == "system" {
                result.push(msg.clone());
            }
        }

        // 统计被压缩消息的特征
        let old_messages: Vec<&CompactableMessage> = messages.iter().take(skip).collect();
        let user_count = old_messages.iter().filter(|m| m.role == "user").count();
        let assistant_count = old_messages
            .iter()
            .filter(|m| m.role == "assistant")
            .count();
        let tool_count = old_messages.iter().filter(|m| m.has_tool_use).count();
        let error_count = old_messages.iter().filter(|m| m.is_error).count();
        let total_tokens: u64 = old_messages.iter().map(|m| m.estimated_tokens).sum();

        // 提取关键内容片段（每条消息前 50 字符）
        let mut snippets: Vec<String> = Vec::new();
        for msg in &old_messages {
            let snippet: String = msg.content.chars().take(50).collect();
            if !snippet.trim().is_empty() {
                snippets.push(format!("[{}] {}", msg.role, snippet));
            }
        }

        // 构建摘要内容
        let mut summary_parts = vec![t_with_params(
            "services.compact.compactedOldMessages",
            &[
                ("count", &old_messages.len().to_string()),
                ("users", &user_count.to_string()),
                ("assistants", &assistant_count.to_string()),
                ("tools", &tool_count.to_string()),
                ("errors", &error_count.to_string()),
                ("tokens", &total_tokens.to_string()),
            ],
        )];
        if !snippets.is_empty() {
            let preview_count = snippets.len().min(5);
            summary_parts.push(t("services.compact.keyContentPreview"));
            for s in snippets.iter().take(preview_count) {
                summary_parts.push(format!("  - {}", s));
            }
        }

        let removed_count = skip.saturating_sub(3);
        if removed_count > 0 {
            result.push(CompactableMessage {
                content: summary_parts.join("\n"),
                role: "system".to_string(),
                importance: MessageImportance::Normal,
                estimated_tokens: (summary_parts.join("\n").len() as u64).div_ceil(4),
                has_tool_use: false,
                is_error: false,
                timestamp: chrono::Utc::now(),
            });
        }

        // 保留最近的消息
        for msg in messages.iter().skip(skip) {
            result.push(msg.clone());
        }

        result
    }

    /// 微压缩（移除冗余）。
    fn compact_micro(&self, messages: &[CompactableMessage]) -> Vec<CompactableMessage> {
        let mut result: Vec<CompactableMessage> = Vec::new();

        for msg in messages {
            // 跳过连续重复的系统消息
            if msg.role == "system"
                && let Some(last) = result.last()
                && last.role == "system"
                && last.content == msg.content
            {
                continue;
            }
            result.push(msg.clone());
        }

        result
    }

    /// 获取上次压缩结果。
    pub fn last_result(&self) -> Option<&CompactResult> {
        self.last_result.as_ref()
    }

    /// 获取压缩历史。
    pub fn history(&self) -> &[CompactResult] {
        &self.history
    }

    /// 估算 token 数（简化）。
    pub fn estimate_tokens(text: &str) -> u64 {
        // 粗略估算：1 token ≈ 4 characters
        (text.len() as u64).div_ceil(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_messages(count: usize) -> Vec<CompactableMessage> {
        (0..count)
            .map(|i| CompactableMessage {
                content: format!("Message {}", i),
                role: if i % 3 == 0 {
                    "user".to_string()
                } else {
                    "assistant".to_string()
                },
                importance: if i < 3 {
                    MessageImportance::Critical
                } else {
                    MessageImportance::Normal
                },
                estimated_tokens: 100,
                has_tool_use: i % 5 == 0,
                is_error: false,
                timestamp: chrono::Utc::now(),
            })
            .collect()
    }

    #[test]
    fn context_window_for_model() {
        // 默认 200K
        assert_eq!(
            get_context_window_for_model("poem-sonnet-4-6"),
            CONTEXT_WINDOW_200K
        );
        assert_eq!(
            get_context_window_for_model("poem-opus-4-6"),
            CONTEXT_WINDOW_200K
        );
        assert_eq!(
            get_context_window_for_model("poem-haiku-4-5"),
            CONTEXT_WINDOW_200K
        );

        // 1M 后缀
        assert_eq!(
            get_context_window_for_model("poem-opus-4-6[1m]"),
            CONTEXT_WINDOW_1M
        );
        assert_eq!(
            get_context_window_for_model("poem-opus-4-6-1m"),
            CONTEXT_WINDOW_1M
        );

        // 未知模型默认 200K
        assert_eq!(
            get_context_window_for_model("unknown-model"),
            DEFAULT_CONTEXT_WINDOW
        );
    }

    #[test]
    fn config_for_model() {
        let config = CompactConfig::for_model("poem-sonnet-4-6");
        assert_eq!(config.model_id, Some("poem-sonnet-4-6".to_string()));
        assert_eq!(config.context_window(), CONTEXT_WINDOW_200K);
        assert_eq!(config.token_threshold(), 160_000); // 200K * 0.8

        let config_1m = CompactConfig::for_model("poem-opus-4-6[1m]");
        assert_eq!(config_1m.context_window(), CONTEXT_WINDOW_1M);
        assert_eq!(config_1m.token_threshold(), 800_000); // 1M * 0.8
    }

    #[test]
    fn config_with_model() {
        let config = CompactConfig::default().with_model("poem-opus-4-6[1m]");
        assert_eq!(config.context_window(), CONTEXT_WINDOW_1M);
    }

    #[test]
    fn should_compact_threshold() {
        let config = CompactConfig::default();
        // 默认阈值 = 200K * 0.8 = 160_000
        let service = CompactService::new(config);
        assert!(service.should_compact(170_000)); // 高于阈值
        assert!(!service.should_compact(50_000)); // 低于阈值
    }

    #[test]
    fn should_compact_for_1m_model() {
        let config = CompactConfig::for_model("poem-opus-4-6[1m]");
        // 1M 阈值 = 1M * 0.8 = 800_000
        let service = CompactService::new(config);
        assert!(service.should_compact(850_000)); // 高于阈值
        assert!(!service.should_compact(100_000)); // 低于阈值
    }

    #[test]
    fn compact_keep_recent() {
        let config = CompactConfig {
            strategy: CompactStrategy::KeepRecent,
            keep_recent_count: 5,
            ..Default::default()
        };
        let mut service = CompactService::new(config);
        let messages = make_messages(20);
        let result = service.compact(&messages);
        assert!(result.messages_after <= 20);
        assert!(result.messages_removed > 0 || result.messages_after == 20);
    }

    #[test]
    fn compact_by_importance() {
        let config = CompactConfig {
            strategy: CompactStrategy::ImportanceBased,
            max_messages_after_compact: 10,
            ..Default::default()
        };
        let mut service = CompactService::new(config);
        let messages = make_messages(30);
        let result = service.compact(&messages);
        assert!(result.messages_after <= 30);
        // 关键消息应该被保留
        assert!(result.critical_kept > 0);
    }

    #[test]
    fn compact_micro_removes_duplicates() {
        let config = CompactConfig {
            strategy: CompactStrategy::MicroCompact,
            ..Default::default()
        };
        let mut service = CompactService::new(config);
        let mut messages = make_messages(5);
        // 添加重复系统消息
        messages.insert(
            3,
            CompactableMessage {
                content: "system msg".to_string(),
                role: "system".to_string(),
                importance: MessageImportance::Low,
                estimated_tokens: 10,
                has_tool_use: false,
                is_error: false,
                timestamp: chrono::Utc::now(),
            },
        );
        messages.insert(
            4,
            CompactableMessage {
                content: "system msg".to_string(),
                role: "system".to_string(),
                importance: MessageImportance::Low,
                estimated_tokens: 10,
                has_tool_use: false,
                is_error: false,
                timestamp: chrono::Utc::now(),
            },
        );
        let result = service.compact(&messages);
        assert!(result.messages_after < messages.len());
    }

    #[test]
    fn compact_history() {
        let config = CompactConfig::default();
        let mut service = CompactService::new(config);
        let messages = make_messages(10);
        service.compact(&messages);
        service.compact(&messages);
        assert_eq!(service.history().len(), 2);
    }

    #[test]
    fn compact_result_tracks_tokens() {
        let config = CompactConfig {
            strategy: CompactStrategy::KeepRecent,
            keep_recent_count: 3,
            ..Default::default()
        };
        let mut service = CompactService::new(config);
        let messages = make_messages(10);
        let result = service.compact(&messages);
        assert!(result.tokens_after <= result.tokens_before);
    }

    #[test]
    fn warning_approaching_limit() {
        let config = CompactConfig::default();
        let mut service = CompactService::new(config);
        // 阈值 = 160_000，窗口 = 200_000
        let warnings = service.check_warnings(170_000);
        assert!(!warnings.is_empty());
        assert!(matches!(
            warnings[0],
            CompactWarning::ApproachingLimit { .. }
        ));
    }

    #[test]
    fn warning_exceeded_limit() {
        let config = CompactConfig::default();
        let mut service = CompactService::new(config);
        // 窗口 = 200_000
        let warnings = service.check_warnings(250_000);
        assert!(!warnings.is_empty());
        assert!(matches!(warnings[0], CompactWarning::ExceededLimit { .. }));
    }

    #[test]
    fn warning_for_1m_model() {
        let config = CompactConfig::for_model("poem-opus-4-6[1m]");
        let mut service = CompactService::new(config);
        // 1M 窗口，阈值 = 800_000
        let warnings = service.check_warnings(850_000);
        assert!(matches!(
            warnings[0],
            CompactWarning::ApproachingLimit { .. }
        ));

        let warnings = service.check_warnings(1_100_000);
        assert!(matches!(warnings[0], CompactWarning::ExceededLimit { .. }));
    }

    #[test]
    fn estimate_tokens() {
        let tokens = CompactService::estimate_tokens("Hello, world!");
        assert!(tokens > 0);
        assert!(tokens < 10);
    }

    #[test]
    fn service_for_model() {
        let service = CompactService::for_model("poem-opus-4-6[1m]");
        assert_eq!(service.config.context_window(), CONTEXT_WINDOW_1M);
        assert!(service.should_compact(850_000));
        assert!(!service.should_compact(100_000));
    }
}
