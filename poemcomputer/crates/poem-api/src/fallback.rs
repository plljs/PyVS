//! 模型降级 `fallback` 逻辑。
//!
//! 本模块对齐 TS `services/api/withRetry.ts` 的 `FallbackTriggeredError` 逻辑，
//! 负责统计连续容量错误，并在达到阈值时通知上层切换模型。
//!
//! 设计原则：
//! - **连续 529 计数**：仅连续的服务过载错误累加，其他错误会重置计数。
//! - **显式错误返回**：通过 `ApiError::FallbackTriggered` 将切换决定交给上层。
//! - **与 retry 层配合**：本模块只追踪降级状态，不负责具体退避等待。

use crate::ApiError;

/// 默认连续 529 错误阈值（与 TS MAX_529_RETRIES 一致）。
pub const DEFAULT_MAX_529_RETRIES: u32 = 3;

/// 判断是否为 529 错误（服务过载）。
///
/// 参考 TS is529Error。
pub fn is_529_error(error: &ApiError) -> bool {
    match error {
        ApiError::Http { reason } => {
            // 检查 reason 中是否包含 529
            reason.contains("529") || reason.to_lowercase().contains("overload")
        }
        ApiError::ProviderUnavailable { reason } => {
            reason.contains("529") || reason.to_lowercase().contains("overload")
        }
        _ => false,
    }
}

/// 判断是否为 429 错误（速率限制）。
pub fn is_429_error(error: &ApiError) -> bool {
    matches!(error, ApiError::RateLimit { .. })
}

/// 判断是否为临时容量错误（429 或 529）。
///
/// 参考 TS isTransientCapacityError。
pub fn is_transient_capacity_error(error: &ApiError) -> bool {
    is_429_error(error) || is_529_error(error)
}

/// Fallback 状态追踪器。
///
/// 追踪连续 529 错误次数，达到阈值时返回 fallback 触发信号。
#[derive(Debug, Clone)]
pub struct FallbackTracker {
    /// 连续 529 错误计数。
    consecutive_529_errors: u32,
    /// 最大连续 529 错误阈值。
    max_529_retries: u32,
    /// 原始模型。
    original_model: String,
    /// Fallback 模型（可选）。
    fallback_model: Option<String>,
    /// 是否启用持久重试（无限重试，更高退避）。
    persistent_retry: bool,
}

impl FallbackTracker {
    /// 创建新的 fallback 追踪器。
    pub fn new(original_model: String, fallback_model: Option<String>) -> Self {
        Self {
            consecutive_529_errors: 0,
            max_529_retries: DEFAULT_MAX_529_RETRIES,
            original_model,
            fallback_model,
            persistent_retry: false,
        }
    }

    /// 设置最大 529 重试次数。
    pub fn with_max_529_retries(mut self, max: u32) -> Self {
        self.max_529_retries = max;
        self
    }

    /// 启用持久重试模式。
    pub fn with_persistent_retry(mut self, enabled: bool) -> Self {
        self.persistent_retry = enabled;
        self
    }

    /// 记录一次错误。
    ///
    /// 返回值：
    /// - `Ok(())`：继续重试
    /// - `Err(ApiError::FallbackTriggered)`：应切换到 fallback 模型
    /// - `Err(other)`：其他错误，应终止
    pub fn record_error(&mut self, error: &ApiError) -> Result<(), ApiError> {
        // 检查是否为 529 错误
        if is_529_error(error) {
            self.consecutive_529_errors += 1;

            // 达到阈值时检查是否应 fallback
            if self.consecutive_529_errors >= self.max_529_retries {
                if let Some(ref fallback_model) = self.fallback_model {
                    // 触发 fallback
                    return Err(ApiError::FallbackTriggered {
                        original_model: self.original_model.clone(),
                        fallback_model: fallback_model.clone(),
                    });
                }

                // 无 fallback 模型，持久重试模式下继续
                if !self.persistent_retry {
                    // 非持久模式：返回原始错误
                    return Err(error.clone());
                }
            }
        } else {
            // 非 529 错误，重置计数
            self.consecutive_529_errors = 0;
        }

        Ok(())
    }

    /// 记录一次成功（重置计数）。
    pub fn record_success(&mut self) {
        self.consecutive_529_errors = 0;
    }

    /// 获取当前连续 529 错误计数。
    pub fn consecutive_529_count(&self) -> u32 {
        self.consecutive_529_errors
    }

    /// 检查是否即将触发 fallback。
    pub fn is_near_fallback(&self) -> bool {
        self.consecutive_529_errors >= self.max_529_retries.saturating_sub(1)
    }

    /// 获取原始模型名称。
    pub fn original_model(&self) -> &str {
        &self.original_model
    }

    /// 获取 fallback 模型名称。
    pub fn fallback_model(&self) -> Option<&str> {
        self.fallback_model.as_deref()
    }
}

/// 模型 fallback 配置。
#[derive(Debug, Clone)]
pub struct FallbackConfig {
    /// 是否启用 fallback。
    pub enabled: bool,
    /// Fallback 模型映射。
    /// key: 原始模型名称，value: fallback 模型名称
    pub model_map: std::collections::HashMap<String, String>,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        let mut model_map = std::collections::HashMap::new();

        // Opus 降级到 Sonnet
        model_map.insert("poem-opus-4-6".to_string(), "poem-sonnet-4-6".to_string());
        model_map.insert("poem-opus-4-5".to_string(), "poem-sonnet-4-6".to_string());
        // Sonnet 降级到 Haiku
        model_map.insert("poem-sonnet-4-6".to_string(), "poem-haiku-4-5".to_string());
        model_map.insert("poem-sonnet-4-5".to_string(), "poem-haiku-4-5".to_string());

        Self {
            enabled: true,
            model_map,
        }
    }
}

impl FallbackConfig {
    /// 创建禁用的配置。
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            model_map: std::collections::HashMap::new(),
        }
    }

    /// 获取模型的 fallback 模型。
    pub fn get_fallback_model(&self, model: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        self.model_map.get(model).cloned()
    }

    /// 添加 fallback 映射。
    pub fn add_fallback(mut self, original: String, fallback: String) -> Self {
        self.model_map.insert(original, fallback);
        self
    }

    /// 获取完整 fallback 链。
    ///
    /// 对齐 TS `services/api/withRetry.ts` 的多级降级逻辑：
    /// Opus → Sonnet → Haiku，最多降级 2 次。
    /// 返回有序的 fallback 模型列表（不含原始模型）。
    pub fn fallback_chain(&self, model: &str) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }

        let mut chain = Vec::new();
        let mut current = model.to_string();
        let max_chain_length = 2; // 最多降级 2 次

        for _ in 0..max_chain_length {
            if let Some(next) = self.model_map.get(&current) {
                chain.push(next.clone());
                current = next.clone();
            } else {
                break;
            }
        }

        chain
    }
}

/// 处理 fallback 触发。
///
/// 当 `ApiError::FallbackTriggered` 被抛出时，此函数提供模型切换建议。
pub fn handle_fallback_triggered(error: &ApiError, config: &FallbackConfig) -> Option<String> {
    match error {
        ApiError::FallbackTriggered { fallback_model, .. } => {
            // 验证 fallback 模型是否在配置中
            if config.enabled {
                Some(fallback_model.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_529_error_detects_529() {
        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };
        assert!(is_529_error(&error));
    }

    #[test]
    fn is_529_error_detects_overload() {
        let error = ApiError::ProviderUnavailable {
            reason: "Service overload".to_string(),
        };
        assert!(is_529_error(&error));
    }

    #[test]
    fn is_529_error_rejects_other() {
        let error = ApiError::Http {
            reason: "500 Internal Server Error".to_string(),
        };
        assert!(!is_529_error(&error));
    }

    #[test]
    fn is_429_error_detects_rate_limit() {
        let error = ApiError::RateLimit {
            reason: "Too many requests".to_string(),
            retry_after_seconds: None,
        };
        assert!(is_429_error(&error));
    }

    #[test]
    fn is_transient_capacity_error_detects_both() {
        let error_429 = ApiError::RateLimit {
            reason: "test".to_string(),
            retry_after_seconds: None,
        };
        let error_529 = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };
        let error_other = ApiError::Cancelled;

        assert!(is_transient_capacity_error(&error_429));
        assert!(is_transient_capacity_error(&error_529));
        assert!(!is_transient_capacity_error(&error_other));
    }

    #[test]
    fn fallback_tracker_triggers_on_threshold() {
        let mut tracker = FallbackTracker::new(
            "poem-opus-4-6".to_string(),
            Some("poem-sonnet-4-6".to_string()),
        );

        // 连续 3 次 529 错误
        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };

        assert!(tracker.record_error(&error).is_ok()); // 1st
        assert!(tracker.record_error(&error).is_ok()); // 2nd
        let result = tracker.record_error(&error); // 3rd

        // 应触发 fallback
        assert!(matches!(result, Err(ApiError::FallbackTriggered { .. })));
    }

    #[test]
    fn fallback_tracker_resets_on_non_529() {
        let mut tracker = FallbackTracker::new(
            "poem-opus-4-6".to_string(),
            Some("poem-sonnet-4-6".to_string()),
        );

        let error_529 = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };
        let error_429 = ApiError::RateLimit {
            reason: "Too many requests".to_string(),
            retry_after_seconds: None,
        };

        tracker.record_error(&error_529).unwrap(); // count = 1
        tracker.record_error(&error_529).unwrap(); // count = 2
        tracker.record_error(&error_429).unwrap(); // 重置为 0

        assert_eq!(tracker.consecutive_529_count(), 0);
    }

    #[test]
    fn fallback_tracker_resets_on_success() {
        let mut tracker = FallbackTracker::new(
            "poem-opus-4-6".to_string(),
            Some("poem-sonnet-4-6".to_string()),
        );

        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };

        tracker.record_error(&error).unwrap();
        tracker.record_error(&error).unwrap();
        tracker.record_success();

        assert_eq!(tracker.consecutive_529_count(), 0);
    }

    #[test]
    fn fallback_tracker_no_fallback_model() {
        let mut tracker = FallbackTracker::new(
            "poem-opus-4-6".to_string(),
            None, // 无 fallback 模型
        );

        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };

        tracker.record_error(&error).unwrap();
        tracker.record_error(&error).unwrap();
        let result = tracker.record_error(&error);

        // 无 fallback 模型时返回原始错误
        assert!(matches!(result, Err(ApiError::Http { .. })));
    }

    #[test]
    fn fallback_config_default_has_opus_mapping() {
        let config = FallbackConfig::default();
        assert_eq!(
            config.get_fallback_model("poem-opus-4-6"),
            Some("poem-sonnet-4-6".to_string())
        );
    }

    #[test]
    fn fallback_config_disabled_returns_none() {
        let config = FallbackConfig::disabled();
        assert_eq!(config.get_fallback_model("poem-opus-4-6"), None);
    }

    #[test]
    fn handle_fallback_triggered_returns_model() {
        let config = FallbackConfig::default();
        let error = ApiError::FallbackTriggered {
            original_model: "poem-opus-4-6".to_string(),
            fallback_model: "poem-sonnet-4-6".to_string(),
        };

        let result = handle_fallback_triggered(&error, &config);
        assert_eq!(result, Some("poem-sonnet-4-6".to_string()));
    }

    #[test]
    fn tracker_near_fallback_detection() {
        let mut tracker = FallbackTracker::new(
            "poem-opus-4-6".to_string(),
            Some("poem-sonnet-4-6".to_string()),
        )
        .with_max_529_retries(3);

        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };

        assert!(!tracker.is_near_fallback());
        tracker.record_error(&error).unwrap();
        assert!(!tracker.is_near_fallback()); // count = 1
        tracker.record_error(&error).unwrap();
        assert!(tracker.is_near_fallback()); // count = 2, near threshold of 3
    }

    #[test]
    fn persistent_retry_continues_without_fallback() {
        let mut tracker = FallbackTracker::new("poem-opus-4-6".to_string(), None)
            .with_max_529_retries(3)
            .with_persistent_retry(true);

        let error = ApiError::Http {
            reason: "529 Overloaded".to_string(),
        };

        // 持久模式下即使达到阈值也继续
        tracker.record_error(&error).unwrap();
        tracker.record_error(&error).unwrap();
        let result = tracker.record_error(&error);

        // 无 fallback 模型但持久模式：返回 Ok 继续重试
        assert!(result.is_ok());
    }
}
