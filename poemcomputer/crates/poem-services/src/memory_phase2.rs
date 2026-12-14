//! Phase 2：locked-down Agent 记忆整合。
//!
//! 将 Phase 1 提取的原始记忆整合为结构化、去重、优先级排序的记忆：
//! - 确保 git baseline repository
//! - 构建 locked-down agent config（无网络、无审批、无工具执行）
//! - 调用 LLM 整合记忆
//! - 重置 git baseline
//! - 验证整合产物
//!
//! 参考：Codex `memories/write/src/phase2.rs`。

use crate::extract_memories::LlmProvider;
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memory_workspace_diff, prepare_memory_workspace, reset_memory_workspace_baseline,
    validate_consolidation_artifacts, write_workspace_diff,
};
use poem_telemetry::runtime_metrics;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;
use tracing::{debug, warn};

/// Phase 2 整合配置。
#[derive(Debug, Clone)]
pub struct Phase2Config {
    /// 最多整合的原始记忆数。
    pub max_raw_memories: usize,
    /// 整合模型名。
    pub consolidation_model: String,
    /// 推理强度。
    pub reasoning_effort: String,
}

impl Default for Phase2Config {
    fn default() -> Self {
        Self {
            max_raw_memories: 100,
            consolidation_model: "claude-sonnet-5-20250814".to_string(),
            reasoning_effort: "medium".to_string(),
        }
    }
}

/// Phase 2 单个整合任务的输入。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Phase2Input {
    /// rollout ID。
    pub rollout_id: String,
    /// 原始记忆 JSON。
    pub raw_memory: String,
    /// rollout 摘要。
    pub rollout_summary: String,
}

/// Phase 2 执行结果。
#[derive(Debug, Clone, Default)]
pub struct Phase2Result {
    /// 是否成功。
    pub success: bool,
    /// 整合产物列表。
    pub artifacts: Vec<String>,
    /// 处理的原始记忆数。
    pub memories_processed: usize,
    /// 错误信息（如果失败）。
    pub error: Option<String>,
}

/// 全局 Phase 2 锁（防止并发整合）。
static PHASE2_LOCK: Mutex<()> = Mutex::const_new(());

/// 运行 Phase 2 记忆整合。
///
/// `workspace_root` 是记忆工作区根目录；`inputs` 是 Phase 1 的输出；
/// `provider` 是 LLM provider；`config` 是整合配置。
pub async fn run_phase2(
    workspace_root: &Path,
    inputs: Vec<Phase2Input>,
    provider: Arc<dyn LlmProvider>,
    config: Phase2Config,
) -> Phase2Result {
    let start = Instant::now();
    // 获取全局锁
    let _guard = PHASE2_LOCK.lock().await;
    debug!("{}", t("services.phase2AcquiredLockStartingConsolidation"));

    // 限制输入数量
    let inputs: Vec<Phase2Input> = inputs.into_iter().take(config.max_raw_memories).collect();

    if inputs.is_empty() {
        debug!("{}", t("services.phase2NoInputSkipped"));
        return Phase2Result {
            success: true,
            artifacts: vec![],
            memories_processed: 0,
            error: None,
        };
    }

    // 准备工作区
    if let Err(e) = prepare_memory_workspace(workspace_root).await {
        return Phase2Result {
            success: false,
            artifacts: vec![],
            memories_processed: 0,
            error: Some(t_with_params(
                "services.memoryPhase2.prepareWorkspaceFailed",
                &[("error", &e.to_string())],
            )),
        };
    }

    // 检查现有变更
    let pre_diff = match memory_workspace_diff(workspace_root).await {
        Ok(d) => d,
        Err(e) => {
            return Phase2Result {
                success: false,
                artifacts: vec![],
                memories_processed: 0,
                error: Some(t_with_params(
                    "services.memoryPhase2.checkChangesFailed",
                    &[("error", &e.to_string())],
                )),
            };
        }
    };

    // 写入 Phase 1 outputs 到工作区
    let inputs_json = match serde_json::to_string(&inputs) {
        Ok(j) => j,
        Err(e) => {
            return Phase2Result {
                success: false,
                artifacts: vec![],
                memories_processed: 0,
                error: Some(t_with_params(
                    "services.memoryPhase2.serializeInputFailed",
                    &[("error", &e.to_string())],
                )),
            };
        }
    };

    let inputs_path = workspace_root.join("phase1_outputs.json");
    if let Err(e) = tokio::fs::write(&inputs_path, &inputs_json).await {
        return Phase2Result {
            success: false,
            artifacts: vec![],
            memories_processed: 0,
            error: Some(t_with_params(
                "services.memoryPhase2.writePhase1OutputsFailed",
                &[("error", &e.to_string())],
            )),
        };
    }

    // 检查是否有新变更
    let post_diff = match memory_workspace_diff(workspace_root).await {
        Ok(d) => d,
        Err(e) => {
            return Phase2Result {
                success: false,
                artifacts: vec![],
                memories_processed: 0,
                error: Some(t_with_params(
                    "services.memoryPhase2.checkChangesFailed2",
                    &[("error", &e.to_string())],
                )),
            };
        }
    };

    if !post_diff.has_changes() && !pre_diff.has_changes() {
        debug!("{}", t("services.phase2NoChangesSkippedConsolidation"));
        return Phase2Result {
            success: true,
            artifacts: vec![],
            memories_processed: inputs.len(),
            error: None,
        };
    }

    // 写入 diff 供 Agent 查看
    if let Err(e) = write_workspace_diff(workspace_root, &post_diff).await {
        warn!(
            "{}",
            t_with_params(
                "services.phase2WriteDiffFailed",
                &[("error", &e.to_string())]
            )
        );
    }

    // 构建整合 prompt
    let prompt = build_consolidation_prompt(&inputs);

    // 调用 LLM 整合（locked-down：无工具执行，仅 LLM）
    let response = match provider.complete(&config.consolidation_model, &prompt) {
        Ok(r) => r,
        Err(e) => {
            return Phase2Result {
                success: false,
                artifacts: vec![],
                memories_processed: 0,
                error: Some(t_with_params(
                    "services.memoryPhase2.llmCallFailed",
                    &[("error", &e.to_string())],
                )),
            };
        }
    };

    // 写入整合结果到 MEMORY.md
    let memory_md = workspace_root.join("MEMORY.md");
    if let Err(e) = tokio::fs::write(&memory_md, &response).await {
        return Phase2Result {
            success: false,
            artifacts: vec![],
            memories_processed: inputs.len(),
            error: Some(t_with_params(
                "services.memoryPhase2.writeMemoryMdFailed",
                &[("error", &e.to_string())],
            )),
        };
    }

    // 重置 baseline
    if let Err(e) = reset_memory_workspace_baseline(workspace_root).await {
        warn!(
            "{}",
            t_with_params(
                "services.phase2ResetBaselineFailed",
                &[("error", &e.to_string())]
            )
        );
    }

    // 验证产物
    let artifacts = match validate_consolidation_artifacts(workspace_root).await {
        Ok(a) => a,
        Err(e) => {
            warn!(
                "{}",
                t_with_params(
                    "services.phase2ValidateArtifactsFailed",
                    &[("error", &e.to_string())]
                )
            );
            vec!["MEMORY.md".to_string()]
        }
    };

    debug!(
        "{}",
        t_with_params(
            "services.phase2Completed",
            &[("artifacts", &format!("{:?}", artifacts))]
        )
    );

    // 指标埋点：记录 Phase 2 端到端耗时
    let elapsed_ms = start.elapsed().as_millis() as f64;
    runtime_metrics().record_memory_phase2(elapsed_ms);

    Phase2Result {
        success: true,
        artifacts,
        memories_processed: inputs.len(),
        error: None,
    }
}

/// 构建整合 prompt。
fn build_consolidation_prompt(inputs: &[Phase2Input]) -> String {
    let mut summaries = Vec::new();
    for input in inputs.iter().take(10) {
        summaries.push(format!("- {}: {}", input.rollout_id, input.rollout_summary));
    }

    t_with_params(
        "services.phase2ConsolidationPrompt",
        &[("summaries", &summaries.join("\n"))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract_memories::LlmError;
    use tempfile::TempDir;

    struct MockProvider;

    impl LlmProvider for MockProvider {
        fn complete(&self, _model: &str, _prompt: &str) -> Result<String, LlmError> {
            Ok("# Memory\n\nIntegrated memories.".to_string())
        }
    }

    #[tokio::test]
    async fn test_phase2_basic() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        let inputs = vec![Phase2Input {
            rollout_id: "test-1".to_string(),
            raw_memory: "[]".to_string(),
            rollout_summary: "Test summary".to_string(),
        }];

        let provider: Arc<dyn LlmProvider> = Arc::new(MockProvider);
        let config = Phase2Config::default();

        let result = run_phase2(root, inputs, provider, config).await;
        assert!(result.success);
        assert!(root.join("MEMORY.md").exists());
    }
}
