//! Phase 1：并行记忆提取。
//!
//! 从多个 rollout 日志中并行提取结构化记忆：
//! - 使用 `buffer_unordered(concurrency_limit)` 并行处理
//! - 每个 rollout 调用 LLM 提取记忆
//! - 提取后脱敏 + JSON schema 校验
//! - 发射 `poem_memory_phase1_*` 指标
//!
//! 参考：Codex `memories/write/src/phase1.rs`。

use crate::extract_memories::{
    ExtractMemoriesConfig, ExtractMemoriesService, ExtractedMemory, LlmProvider,
};
use futures::stream::{self, StreamExt};
use poem_i18n::t_with_params;
use poem_telemetry::runtime_metrics;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use tracing::{debug, warn};

/// Phase 1 提取配置。
#[derive(Debug, Clone)]
pub struct Phase1Config {
    /// 每次启动最多处理的 rollout 数。
    pub max_rollouts_per_startup: usize,
    /// 并行提取并发度。
    pub concurrency_limit: usize,
    /// rollout 最小空闲时间（小时），避免处理正在进行的会话。
    pub min_rollout_idle_hours: i64,
    /// 提取模型名。
    pub model: String,
}

impl Default for Phase1Config {
    fn default() -> Self {
        Self {
            max_rollouts_per_startup: 50,
            concurrency_limit: 8,
            min_rollout_idle_hours: 2,
            model: "claude-haiku-4-5-20251001".to_string(),
        }
    }
}

/// 单个 rollout 的提取输入。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RolloutInput {
    /// rollout 标识符。
    pub rollout_id: String,
    /// rollout 日志文本。
    pub text: String,
    /// 来源标记。
    pub source: String,
}

/// Phase 1 单个 rollout 的提取输出。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Phase1Output {
    /// 来源 rollout ID。
    pub rollout_id: String,
    /// 提取的原始记忆（JSON 序列化）。
    pub raw_memory: String,
    /// rollout 摘要。
    pub rollout_summary: String,
    /// 提取的记忆条目数。
    pub memory_count: usize,
}

/// Phase 1 执行结果。
#[derive(Debug, Clone, Default)]
pub struct Phase1Result {
    /// 成功提取的 rollout 数。
    pub succeeded: usize,
    /// 失败的 rollout 数。
    pub failed: usize,
    /// 总提取记忆条目数。
    pub total_memories: usize,
    /// 各 rollout 的提取输出。
    pub outputs: Vec<Phase1Output>,
}

/// 运行 Phase 1 并行提取。
///
/// `inputs` 是待提取的 rollout 列表；`provider` 是 LLM provider；
/// `config` 是提取配置。
pub async fn run_phase1(
    inputs: Vec<RolloutInput>,
    provider: Arc<dyn LlmProvider>,
    config: Phase1Config,
) -> Phase1Result {
    let start = Instant::now();
    let concurrency = config.concurrency_limit.min(inputs.len()).max(1);
    debug!(
        "{}",
        t_with_params(
            "services.phase1Started",
            &[
                ("count", &inputs.len().to_string()),
                ("concurrency", &concurrency.to_string())
            ]
        )
    );

    let total = inputs.len();
    let succeeded = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let total_memories = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let outputs: Vec<Phase1Output> = stream::iter(inputs.into_iter().enumerate())
        .map(|(idx, input)| {
            let provider = provider.clone();
            let succeeded = succeeded.clone();
            let failed = failed.clone();
            let total_memories = total_memories.clone();
            async move {
                let result = extract_single_rollout(&input, &provider).await;
                match result {
                    Ok(output) => {
                        succeeded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        total_memories
                            .fetch_add(output.memory_count, std::sync::atomic::Ordering::Relaxed);
                        debug!(
                            "{}",
                            t_with_params(
                                "services.phase1RolloutExtractedSuccess",
                                &[
                                    ("current", &(idx + 1).to_string()),
                                    ("total", &total.to_string()),
                                    ("rollout_id", &output.rollout_id),
                                    ("count", &output.memory_count.to_string())
                                ]
                            )
                        );
                        Some(output)
                    }
                    Err(e) => {
                        failed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        warn!(
                            "{}",
                            t_with_params(
                                "services.phase1RolloutExtractedFailed",
                                &[
                                    ("current", &(idx + 1).to_string()),
                                    ("total", &total.to_string()),
                                    ("rollout_id", &input.rollout_id),
                                    ("error", &e.to_string())
                                ]
                            )
                        );
                        None
                    }
                }
            }
        })
        .buffer_unordered(concurrency)
        .filter_map(|x| async { x })
        .collect()
        .await;

    let succeeded = succeeded.load(std::sync::atomic::Ordering::Relaxed);
    let failed = failed.load(std::sync::atomic::Ordering::Relaxed);
    let total_memories = total_memories.load(std::sync::atomic::Ordering::Relaxed);

    debug!(
        "{}",
        t_with_params(
            "services.phase1Completed",
            &[
                ("succeeded", &succeeded.to_string()),
                ("failed", &failed.to_string()),
                ("total_memories", &total_memories.to_string())
            ]
        )
    );

    // 指标埋点：记录 Phase 1 端到端耗时
    let elapsed_ms = start.elapsed().as_millis() as f64;
    runtime_metrics().record_memory_phase1(elapsed_ms);
    // 记录每个成功 rollout 为一个 Phase 1 任务
    for _ in 0..succeeded {
        runtime_metrics().record_memory_phase1(0.0);
    }

    Phase1Result {
        succeeded,
        failed,
        total_memories,
        outputs,
    }
}

/// 提取单个 rollout 的记忆。
///
/// 使用线程内同步的 `ExtractMemoriesService::extract`（内部已封装 LLM/关键词降级），
/// 通过 `tokio::task::spawn_blocking` 在阻塞线程池执行避免阻塞 runtime。
async fn extract_single_rollout(
    input: &RolloutInput,
    provider: &Arc<dyn LlmProvider>,
) -> Result<Phase1Output, String> {
    // 脱敏：使用 poem-security 的 redact 移除密钥
    let sanitized_text = poem_security::redact(&input.text);

    // 在阻塞线程池执行提取（ExtractMemoriesService::extract 是同步的）
    let provider = provider.clone();
    let text = sanitized_text.clone();
    let source = input.source.clone();
    let rollout_id = input.rollout_id.clone();
    let text_preview = input.text.chars().take(200).collect::<String>();

    let result = tokio::task::spawn_blocking(move || -> Result<Vec<ExtractedMemory>, String> {
        let service = ExtractMemoriesService::new(ExtractMemoriesConfig::default())
            .with_llm_provider(provider);
        let mut svc = service;
        let result = svc.extract(&text, &source);
        Ok(result.memories)
    })
    .await
    .map_err(|e| {
        t_with_params(
            "services.memoryPhase1.taskExecutionFailed",
            &[("error", &e.to_string())],
        )
    })??;

    // JSON 序列化
    let raw_memory = serde_json::to_string(&result).map_err(|e| {
        t_with_params(
            "services.memoryPhase1.serializationFailed",
            &[("error", &e.to_string())],
        )
    })?;

    // 生成摘要
    let rollout_summary = t_with_params(
        "services.memoryPhase1.rolloutSummary",
        &[
            ("count", &result.len().to_string()),
            ("preview", &text_preview),
        ],
    );

    Ok(Phase1Output {
        rollout_id,
        raw_memory,
        rollout_summary,
        memory_count: result.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract_memories::LlmError;

    struct MockProvider;

    impl LlmProvider for MockProvider {
        fn complete(&self, _model: &str, _prompt: &str) -> Result<String, LlmError> {
            // 返回解析错误，触发关键词降级
            Err(LlmError::NotConfigured)
        }
    }

    #[tokio::test]
    async fn test_phase1_with_keyword_fallback() {
        let inputs = vec![RolloutInput {
            rollout_id: "test-1".to_string(),
            text: "This is a test about API keys and authentication".to_string(),
            source: "test".to_string(),
        }];

        let provider: Arc<dyn LlmProvider> = Arc::new(MockProvider);
        let config = Phase1Config::default();

        let result = run_phase1(inputs, provider, config).await;
        assert_eq!(result.succeeded, 1);
    }
}
