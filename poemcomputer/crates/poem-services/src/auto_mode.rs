//! 自动模式服务。
//!
//! 本模块对齐 TS `utils/permissions/autoMode*`，提供自动模式分类器决策。

use serde::{Deserialize, Serialize};

// ─── Auto Mode State ─────────────────────────────────────────────────────────

/// 自动模式状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoModeState {
    /// 未启用。
    Disabled,
    /// 等待分类器决策。
    AwaitingClassifier,
    /// 分类器允许。
    ClassifierAllowed,
    /// 分类器拒绝。
    ClassifierDenied,
    /// 分类器不可用（回退到提示）。
    ClassifierUnavailable,
}

// ─── Classifier Result ───────────────────────────────────────────────────────

/// 分类器置信度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassifierConfidence {
    High,
    Medium,
    Low,
}

/// 分类器结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassifierResult {
    /// 是否匹配。
    pub matches: bool,
    /// 匹配的描述。
    pub matched_description: Option<String>,
    /// 置信度。
    pub confidence: ClassifierConfidence,
    /// 原因。
    pub reason: String,
}

/// 分类器行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassifierBehavior {
    Allow,
    Deny,
    Ask,
}

/// YOLO 分类器结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoloClassifierResult {
    /// 思考过程。
    pub thinking: Option<String>,
    /// 是否应该阻止。
    pub should_block: bool,
    /// 原因。
    pub reason: String,
    /// 是否不可用。
    pub unavailable: bool,
    /// 转录是否太长。
    pub transcript_too_long: bool,
    /// 使用的模型。
    pub model: String,
    /// 输入 token 数。
    pub input_tokens: u32,
    /// 输出 token 数。
    pub output_tokens: u32,
    /// 持续时间（毫秒）。
    pub duration_ms: u64,
}

// ─── Auto Mode Config ───────────────────────────────────────────────────────

/// 自动模式配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoModeConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 分类器模型。
    pub classifier_model: String,
    /// 分类器超时（毫秒）。
    pub classifier_timeout_ms: u64,
    /// 转录最大长度。
    pub max_transcript_length: usize,
    /// 是否允许分类器不可用时回退到提示。
    pub fallback_to_prompt_on_unavailable: bool,
}

impl Default for AutoModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            classifier_model: "haiku".to_string(),
            classifier_timeout_ms: 10_000,
            max_transcript_length: 100_000,
            fallback_to_prompt_on_unavailable: true,
        }
    }
}

// ─── Auto Mode Service ───────────────────────────────────────────────────────

/// 自动模式服务。
#[derive(Debug)]
pub struct AutoModeService {
    /// 配置。
    config: AutoModeConfig,
    /// 当前状态。
    state: AutoModeState,
    /// 分类器调用统计。
    total_classifier_calls: u64,
    /// 允许次数。
    allow_count: u64,
    /// 拒绝次数。
    deny_count: u64,
    /// 不可用次数。
    unavailable_count: u64,
    /// 总 token 使用量。
    total_input_tokens: u64,
    total_output_tokens: u64,
}

impl AutoModeService {
    /// 创建自动模式服务。
    pub fn new(config: AutoModeConfig) -> Self {
        let state = if config.enabled {
            AutoModeState::AwaitingClassifier
        } else {
            AutoModeState::Disabled
        };
        Self {
            config,
            state,
            total_classifier_calls: 0,
            allow_count: 0,
            deny_count: 0,
            unavailable_count: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
        }
    }

    /// 是否启用。
    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    /// 获取当前状态。
    pub fn state(&self) -> &AutoModeState {
        &self.state
    }

    /// 处理分类器结果。
    pub fn process_classifier_result(
        &mut self,
        result: &YoloClassifierResult,
    ) -> ClassifierBehavior {
        self.total_classifier_calls += 1;
        self.total_input_tokens += result.input_tokens as u64;
        self.total_output_tokens += result.output_tokens as u64;

        if result.unavailable {
            self.unavailable_count += 1;
            self.state = AutoModeState::ClassifierUnavailable;
            return if self.config.fallback_to_prompt_on_unavailable {
                ClassifierBehavior::Ask
            } else {
                ClassifierBehavior::Deny
            };
        }

        if result.should_block {
            self.deny_count += 1;
            self.state = AutoModeState::ClassifierDenied;
            ClassifierBehavior::Deny
        } else {
            self.allow_count += 1;
            self.state = AutoModeState::ClassifierAllowed;
            ClassifierBehavior::Allow
        }
    }

    /// 构建分类器提示。
    pub fn build_classifier_prompt(
        &self,
        command: &str,
        cwd: &str,
        descriptions: &[String],
    ) -> String {
        format!(
            "Evaluate if this tool call is safe to execute without user confirmation.\n\n\
             Command: {}\n\
             Working Directory: {}\n\
             Descriptions: {}\n\n\
             Respond with a JSON object: {{\"should_block\": bool, \"reason\": \"...\"}}",
            command,
            cwd,
            descriptions.join(", ")
        )
    }

    /// 获取统计信息。
    pub fn stats(&self) -> AutoModeStats {
        AutoModeStats {
            total_calls: self.total_classifier_calls,
            allow_count: self.allow_count,
            deny_count: self.deny_count,
            unavailable_count: self.unavailable_count,
            total_input_tokens: self.total_input_tokens,
            total_output_tokens: self.total_output_tokens,
            allow_rate: if self.total_classifier_calls > 0 {
                self.allow_count as f64 / self.total_classifier_calls as f64
            } else {
                0.0
            },
        }
    }
}

/// 自动模式统计。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoModeStats {
    pub total_calls: u64,
    pub allow_count: u64,
    pub deny_count: u64,
    pub unavailable_count: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub allow_rate: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_disabled_by_default() {
        let service = AutoModeService::new(AutoModeConfig::default());
        assert!(!service.is_enabled());
        assert_eq!(*service.state(), AutoModeState::Disabled);
    }

    #[test]
    fn auto_mode_enabled() {
        let config = AutoModeConfig {
            enabled: true,
            ..Default::default()
        };
        let service = AutoModeService::new(config);
        assert!(service.is_enabled());
        assert_eq!(*service.state(), AutoModeState::AwaitingClassifier);
    }

    #[test]
    fn classifier_allows() {
        let config = AutoModeConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoModeService::new(config);
        let result = YoloClassifierResult {
            thinking: None,
            should_block: false,
            reason: "safe command".to_string(),
            unavailable: false,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            duration_ms: 200,
        };
        let behavior = service.process_classifier_result(&result);
        assert_eq!(behavior, ClassifierBehavior::Allow);
        assert_eq!(*service.state(), AutoModeState::ClassifierAllowed);
    }

    #[test]
    fn classifier_denies() {
        let config = AutoModeConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoModeService::new(config);
        let result = YoloClassifierResult {
            thinking: None,
            should_block: true,
            reason: "dangerous command".to_string(),
            unavailable: false,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            duration_ms: 200,
        };
        let behavior = service.process_classifier_result(&result);
        assert_eq!(behavior, ClassifierBehavior::Deny);
        assert_eq!(*service.state(), AutoModeState::ClassifierDenied);
    }

    #[test]
    fn classifier_unavailable_fallback() {
        let config = AutoModeConfig {
            enabled: true,
            fallback_to_prompt_on_unavailable: true,
            ..Default::default()
        };
        let mut service = AutoModeService::new(config);
        let result = YoloClassifierResult {
            thinking: None,
            should_block: false,
            reason: "api error".to_string(),
            unavailable: true,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 0,
            output_tokens: 0,
            duration_ms: 5000,
        };
        let behavior = service.process_classifier_result(&result);
        assert_eq!(behavior, ClassifierBehavior::Ask);
        assert_eq!(*service.state(), AutoModeState::ClassifierUnavailable);
    }

    #[test]
    fn classifier_unavailable_no_fallback() {
        let config = AutoModeConfig {
            enabled: true,
            fallback_to_prompt_on_unavailable: false,
            ..Default::default()
        };
        let mut service = AutoModeService::new(config);
        let result = YoloClassifierResult {
            thinking: None,
            should_block: false,
            reason: "api error".to_string(),
            unavailable: true,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 0,
            output_tokens: 0,
            duration_ms: 5000,
        };
        let behavior = service.process_classifier_result(&result);
        assert_eq!(behavior, ClassifierBehavior::Deny);
    }

    #[test]
    fn stats_tracking() {
        let config = AutoModeConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoModeService::new(config);

        service.process_classifier_result(&YoloClassifierResult {
            thinking: None,
            should_block: false,
            reason: "safe".to_string(),
            unavailable: false,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            duration_ms: 200,
        });
        service.process_classifier_result(&YoloClassifierResult {
            thinking: None,
            should_block: true,
            reason: "dangerous".to_string(),
            unavailable: false,
            transcript_too_long: false,
            model: "haiku".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            duration_ms: 200,
        });

        let stats = service.stats();
        assert_eq!(stats.total_calls, 2);
        assert_eq!(stats.allow_count, 1);
        assert_eq!(stats.deny_count, 1);
        assert!((stats.allow_rate - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn build_classifier_prompt() {
        let service = AutoModeService::new(AutoModeConfig::default());
        let prompt = service.build_classifier_prompt(
            "rm -rf /tmp/test",
            "/home/user",
            &["delete temp files".to_string()],
        );
        assert!(prompt.contains("rm -rf /tmp/test"));
        assert!(prompt.contains("/home/user"));
    }
}
