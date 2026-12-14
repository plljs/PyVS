//! 生产运行时关键路径指标。
//!
//! 此模块只接受有限枚举结果，禁止将 session、trace、tool 名称或用户输入
//! 写入 Prometheus 标签，从结构上约束指标基数。

use poem_i18n::t;
use poem_metrics::{
    Counter, Gauge, Histogram, MetricLabels, MetricName, MetricSample, MetricsRegistry,
    PrometheusExporter,
};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

const DURATION_BUCKETS_SECONDS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

/// 关键操作的稳定终态标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetricOutcome {
    /// 操作成功完成。
    Ok,
    /// 操作因可控取消而结束。
    Cancelled,
    /// 操作触发超时边界。
    TimedOut,
    /// 操作发生其他错误。
    Error,
}

impl MetricOutcome {
    const ALL: [Self; 4] = [Self::Ok, Self::Cancelled, Self::TimedOut, Self::Error];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MetricOperation {
    Query,
    Provider,
    Tool,
    Mcp,
    Agent,
    Sandbox,
}

impl MetricOperation {
    const ALL: [Self; 6] = [
        Self::Query,
        Self::Provider,
        Self::Tool,
        Self::Mcp,
        Self::Agent,
        Self::Sandbox,
    ];

    const fn metric_name(self) -> &'static str {
        match self {
            Self::Query => "poem_query_total",
            Self::Provider => "poem_provider_request_total",
            Self::Tool => "poem_tool_execution_total",
            Self::Mcp => "poem_mcp_request_total",
            Self::Agent => "poem_agent_launch_total",
            Self::Sandbox => "poem_sandbox_execution_total",
        }
    }

    const fn duration_name(self) -> &'static str {
        match self {
            Self::Query => "poem_query_duration_seconds",
            Self::Provider => "poem_provider_request_duration_seconds",
            Self::Tool => "poem_tool_execution_duration_seconds",
            Self::Mcp => "poem_mcp_request_duration_seconds",
            Self::Agent => "poem_agent_launch_duration_seconds",
            Self::Sandbox => "poem_sandbox_execution_duration_seconds",
        }
    }

    const fn help(self) -> &'static str {
        match self {
            Self::Query => "Completed PoemAI query turns by outcome.",
            Self::Provider => "Completed model provider requests by outcome.",
            Self::Tool => "Completed tool executions by outcome.",
            Self::Mcp => "Completed MCP tools/call requests by outcome.",
            Self::Agent => "Completed Agent launch operations by outcome.",
            Self::Sandbox => "Completed sandbox executions by outcome.",
        }
    }

    const fn duration_help(self) -> &'static str {
        match self {
            Self::Query => "PoemAI query turn duration in seconds.",
            Self::Provider => "Model provider request duration in seconds.",
            Self::Tool => "Tool execution duration in seconds.",
            Self::Mcp => "MCP tools/call request duration in seconds.",
            Self::Agent => "Agent launch operation duration in seconds.",
            Self::Sandbox => "Sandbox execution duration in seconds.",
        }
    }
}

struct OperationMetrics {
    counters: BTreeMap<MetricOutcome, Arc<Counter>>,
    histograms: BTreeMap<MetricOutcome, Arc<Histogram>>,
}

/// 生产运行时的低基数指标集合。
pub struct RuntimeMetrics {
    registry: MetricsRegistry,
    operations: BTreeMap<MetricOperation, OperationMetrics>,
    active_queries: Arc<Gauge>,
    active_agents: Arc<Gauge>,
    active_mcp_blocking_providers: Arc<Gauge>,
    mcp_blocking_admission_counters: BTreeMap<MetricOutcome, Arc<Counter>>,
    mcp_blocking_wait_histograms: BTreeMap<MetricOutcome, Arc<Histogram>>,
    provider_token_counters: BTreeMap<&'static str, Arc<Counter>>,
    response_cache_counters: BTreeMap<&'static str, Arc<Counter>>,
    model_route_counters: BTreeMap<(&'static str, &'static str, &'static str), Arc<Counter>>,
    model_provider_route_counters: BTreeMap<(&'static str, &'static str), Arc<Counter>>,
    // 新增指标：turn/guardian/goal/hooks/memory 维度
    turn_e2e_histogram: Arc<Histogram>,
    turn_ttft_histogram: Arc<Histogram>,
    turn_tool_calls_histogram: Arc<Histogram>,
    guardian_review_counter: Arc<Counter>,
    guardian_review_histogram: Arc<Histogram>,
    goal_created_counter: Arc<Counter>,
    goal_completed_counter: Arc<Counter>,
    goal_duration_histogram: Arc<Histogram>,
    hooks_run_counter: Arc<Counter>,
    hooks_run_histogram: Arc<Histogram>,
    memory_phase1_counter: Arc<Counter>,
    memory_phase1_histogram: Arc<Histogram>,
    memory_phase2_counter: Arc<Counter>,
    memory_phase2_histogram: Arc<Histogram>,
    permission_decision_counter: Arc<Counter>,
}

impl RuntimeMetrics {
    /// 构造独立注册表，主要用于嵌入式运行时与测试。
    pub fn new() -> Self {
        let registry = MetricsRegistry::new();
        let mut operations = BTreeMap::new();
        for operation in MetricOperation::ALL {
            let mut counters = BTreeMap::new();
            let mut histograms = BTreeMap::new();
            for outcome in MetricOutcome::ALL {
                let labels = outcome_labels(outcome);
                counters.insert(
                    outcome,
                    registry.register_counter(
                        Counter::new(MetricName::new(operation.metric_name()), operation.help())
                            .with_labels(labels.clone()),
                    ),
                );
                histograms.insert(
                    outcome,
                    registry.register_histogram(
                        Histogram::new(
                            MetricName::new(operation.duration_name()),
                            operation.duration_help(),
                            DURATION_BUCKETS_SECONDS.to_vec(),
                        )
                        .with_labels(labels),
                    ),
                );
            }
            operations.insert(
                operation,
                OperationMetrics {
                    counters,
                    histograms,
                },
            );
        }
        let active_queries = registry.register_gauge(Gauge::new(
            MetricName::new("poem_active_queries"),
            "Currently executing query turns.",
        ));
        let active_agents = registry.register_gauge(Gauge::new(
            MetricName::new("poem_active_agents"),
            "Currently executing Agent launch operations.",
        ));
        let active_mcp_blocking_providers = registry.register_gauge(Gauge::new(
            MetricName::new("poem_mcp_blocking_provider_active"),
            "Currently executing synchronous MCP provider calls on the blocking pool.",
        ));
        let mut mcp_blocking_admission_counters = BTreeMap::new();
        let mut mcp_blocking_wait_histograms = BTreeMap::new();
        for outcome in MetricOutcome::ALL {
            let labels = outcome_labels(outcome);
            mcp_blocking_admission_counters.insert(
                outcome,
                registry.register_counter(
                    Counter::new(
                        MetricName::new("poem_mcp_blocking_admission_total"),
                        "MCP synchronous-provider blocking-pool admissions by outcome.",
                    )
                    .with_labels(labels.clone()),
                ),
            );
            mcp_blocking_wait_histograms.insert(
                outcome,
                registry.register_histogram(
                    Histogram::new(
                        MetricName::new("poem_mcp_blocking_admission_wait_seconds"),
                        "Time spent waiting for MCP synchronous-provider blocking-pool admission.",
                        DURATION_BUCKETS_SECONDS.to_vec(),
                    )
                    .with_labels(labels),
                ),
            );
        }
        let mut provider_token_counters = BTreeMap::new();
        for token_type in ["input", "output", "cache_creation", "cache_read"] {
            let mut labels = MetricLabels::new();
            labels.insert("type".to_string(), token_type.to_string());
            provider_token_counters.insert(
                token_type,
                registry.register_counter(
                    Counter::new(
                        MetricName::new("poem_provider_tokens_total"),
                        "Model provider tokens reported by usage type.",
                    )
                    .with_labels(labels),
                ),
            );
        }
        let mut response_cache_counters = BTreeMap::new();
        for result in ["hit", "miss", "bypass"] {
            let mut labels = MetricLabels::new();
            labels.insert("result".to_string(), result.to_string());
            response_cache_counters.insert(
                result,
                registry.register_counter(
                    Counter::new(
                        MetricName::new("poem_response_cache_total"),
                        "Exact model response cache lookups by result.",
                    )
                    .with_labels(labels),
                ),
            );
        }
        let mut model_route_counters = BTreeMap::new();
        for task_class in [
            "auto",
            "code",
            "conversation",
            "math",
            "vision",
            "compaction",
            "critique",
            "unknown",
        ] {
            for source in ["explicit", "task_class", "default", "unknown"] {
                for fallback in ["false", "true"] {
                    let mut labels = MetricLabels::new();
                    labels.insert("task_class".to_string(), task_class.to_string());
                    labels.insert("source".to_string(), source.to_string());
                    labels.insert("fallback".to_string(), fallback.to_string());
                    model_route_counters.insert(
                        (task_class, source, fallback),
                        registry.register_counter(
                            Counter::new(
                                MetricName::new("poem_model_route_total"),
                                "Per-turn model routing decisions by stable class and source.",
                            )
                            .with_labels(labels),
                        ),
                    );
                }
            }
        }
        let mut model_provider_route_counters = BTreeMap::new();
        for provider in [
            "anthropic",
            "openai",
            "azure",
            "bedrock",
            "vertex",
            "ollama",
            "lmstudio",
            "poemai",
            "other",
        ] {
            for result in ["selected", "success", "fallback", "partial_failure"] {
                let mut labels = MetricLabels::new();
                labels.insert("provider".to_string(), provider.to_string());
                labels.insert("result".to_string(), result.to_string());
                model_provider_route_counters.insert(
                    (provider, result),
                    registry.register_counter(
                        Counter::new(
                            MetricName::new("poem_model_provider_route_total"),
                            "Model provider routing outcomes by bounded provider category.",
                        )
                        .with_labels(labels),
                    ),
                );
            }
        }
        // 新增指标初始化
        let turn_e2e_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_turn_e2e_ms"),
            &t("metrics.turnE2eMs"),
            vec![100.0, 500.0, 1000.0, 5000.0, 10000.0, 60000.0],
        ));
        let turn_ttft_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_turn_ttft_ms"),
            &t("metrics.turnTtftMs"),
            vec![50.0, 100.0, 250.0, 500.0, 1000.0, 5000.0],
        ));
        let turn_tool_calls_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_turn_tool_calls"),
            &t("metrics.turnToolCalls"),
            vec![0.0, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0],
        ));
        let guardian_review_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_guardian_review_total"),
            &t("metrics.guardianReviewTotal"),
        ));
        let guardian_review_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_guardian_review_ms"),
            &t("metrics.guardianReviewMs"),
            vec![10.0, 50.0, 100.0, 500.0, 1000.0],
        ));
        let goal_created_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_goal_created_total"),
            &t("metrics.goalCreatedTotal"),
        ));
        let goal_completed_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_goal_completed_total"),
            &t("metrics.goalCompletedTotal"),
        ));
        let goal_duration_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_goal_duration_s"),
            &t("metrics.goalDurationS"),
            vec![1.0, 10.0, 60.0, 300.0, 600.0, 3600.0],
        ));
        let hooks_run_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_hooks_run_total"),
            &t("metrics.hooksRunTotal"),
        ));
        let hooks_run_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_hooks_run_ms"),
            &t("metrics.hooksRunMs"),
            vec![1.0, 5.0, 10.0, 50.0, 100.0, 500.0],
        ));
        let memory_phase1_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_memory_phase1_jobs"),
            &t("metrics.memoryPhase1Jobs"),
        ));
        let memory_phase1_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_memory_phase1_e2e_ms"),
            &t("metrics.memoryPhase1E2eMs"),
            vec![100.0, 500.0, 1000.0, 5000.0, 10000.0],
        ));
        let memory_phase2_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_memory_phase2_jobs"),
            &t("metrics.memoryPhase2Jobs"),
        ));
        let memory_phase2_histogram = registry.register_histogram(Histogram::new(
            MetricName::new("poem_memory_phase2_e2e_ms"),
            &t("metrics.memoryPhase2E2eMs"),
            vec![1000.0, 5000.0, 10000.0, 30000.0, 60000.0],
        ));
        let permission_decision_counter = registry.register_counter(Counter::new(
            MetricName::new("poem_permission_decision_total"),
            &t("metrics.permissionDecisionTotal"),
        ));

        Self {
            registry,
            operations,
            active_queries,
            active_agents,
            active_mcp_blocking_providers,
            mcp_blocking_admission_counters,
            mcp_blocking_wait_histograms,
            provider_token_counters,
            response_cache_counters,
            model_route_counters,
            model_provider_route_counters,
            turn_e2e_histogram,
            turn_ttft_histogram,
            turn_tool_calls_histogram,
            guardian_review_counter,
            guardian_review_histogram,
            goal_created_counter,
            goal_completed_counter,
            goal_duration_histogram,
            hooks_run_counter,
            hooks_run_histogram,
            memory_phase1_counter,
            memory_phase1_histogram,
            memory_phase2_counter,
            memory_phase2_histogram,
            permission_decision_counter,
        }
    }

    /// 记录一个完整 Query 周期。
    pub fn query_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(
            MetricOperation::Query,
            Some(Arc::clone(&self.active_queries)),
        )
    }

    /// 记录一次完整的模型/工具回合，包括首 token 延迟。
    pub fn turn_guard(self: &Arc<Self>) -> RuntimeTurnGuard {
        RuntimeTurnGuard {
            metrics: Arc::clone(self),
            started: Instant::now(),
            first_token_recorded: false,
            tool_calls: 0,
        }
    }

    /// 记录一次模型 Provider 请求。
    pub fn provider_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(MetricOperation::Provider, None)
    }

    /// 记录一次 Tool 调用。
    pub fn tool_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(MetricOperation::Tool, None)
    }

    /// 记录一次 MCP `tools/call` 请求。
    pub fn mcp_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(MetricOperation::Mcp, None)
    }

    /// 记录一次 Agent 启动或前台执行。
    pub fn agent_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(
            MetricOperation::Agent,
            Some(Arc::clone(&self.active_agents)),
        )
    }

    /// 记录一次 Sandbox 执行。
    pub fn sandbox_guard(self: &Arc<Self>) -> RuntimeMetricGuard {
        self.guard(MetricOperation::Sandbox, None)
    }

    // ── 新增指标记录方法 ──────────────────────────────────────────────

    /// 记录 Turn 端到端耗时（毫秒）。
    pub fn record_turn_e2e_ms(&self, ms: f64) {
        self.turn_e2e_histogram.observe(ms);
    }

    /// 记录 Turn TTFT（首个 token 时间，毫秒）。
    pub fn record_turn_ttft_ms(&self, ms: f64) {
        self.turn_ttft_histogram.observe(ms);
    }

    /// 记录 Turn 内工具调用数。
    pub fn record_turn_tool_calls(&self, count: u64) {
        self.turn_tool_calls_histogram.observe(count as f64);
    }

    /// 记录一次 Guardian 审查（含耗时）。
    pub fn record_guardian_review(&self, ms: f64) {
        self.guardian_review_counter.inc();
        self.guardian_review_histogram.observe(ms);
    }

    /// 记录目标创建。
    pub fn record_goal_created(&self) {
        self.goal_created_counter.inc();
    }

    /// 记录目标完成（含持续时间秒）。
    pub fn record_goal_completed(&self, duration_s: f64) {
        self.goal_completed_counter.inc();
        self.goal_duration_histogram.observe(duration_s);
    }

    /// 记录一次 Hooks 运行（含耗时）。
    pub fn record_hooks_run(&self, ms: f64) {
        self.hooks_run_counter.inc();
        self.hooks_run_histogram.observe(ms);
    }

    /// 记录 Memory Phase 1 任务（含耗时）。
    pub fn record_memory_phase1(&self, ms: f64) {
        self.memory_phase1_counter.inc();
        self.memory_phase1_histogram.observe(ms);
    }

    /// 记录 Memory Phase 2 任务（含耗时）。
    pub fn record_memory_phase2(&self, ms: f64) {
        self.memory_phase2_counter.inc();
        self.memory_phase2_histogram.observe(ms);
    }

    /// 记录一次权限决策。
    pub fn record_permission_decision(&self) {
        self.permission_decision_counter.inc();
    }

    pub fn mcp_blocking_provider_guard(self: &Arc<Self>) -> McpBlockingProviderGuard {
        self.active_mcp_blocking_providers.inc();
        McpBlockingProviderGuard {
            active: Arc::clone(&self.active_mcp_blocking_providers),
        }
    }

    pub fn record_mcp_blocking_admission_ok(&self, wait_seconds: f64) {
        self.record_mcp_blocking_admission(MetricOutcome::Ok, wait_seconds);
    }

    pub fn record_mcp_blocking_admission_cancelled(&self, wait_seconds: f64) {
        self.record_mcp_blocking_admission(MetricOutcome::Cancelled, wait_seconds);
    }

    pub fn record_mcp_blocking_admission_timed_out(&self, wait_seconds: f64) {
        self.record_mcp_blocking_admission(MetricOutcome::TimedOut, wait_seconds);
    }

    pub fn record_mcp_blocking_admission_error(&self, wait_seconds: f64) {
        self.record_mcp_blocking_admission(MetricOutcome::Error, wait_seconds);
    }

    /// 记录提供者报告的 token 使用量，使用固定的低基数标签集。
    pub fn record_provider_usage(
        &self,
        input_tokens: u64,
        output_tokens: u64,
        cache_creation_tokens: u64,
        cache_read_tokens: u64,
    ) {
        for (token_type, count) in [
            ("input", input_tokens),
            ("output", output_tokens),
            ("cache_creation", cache_creation_tokens),
            ("cache_read", cache_read_tokens),
        ] {
            if let Some(counter) = self.provider_token_counters.get(token_type) {
                counter.inc_by(count);
            }
        }
    }

    pub fn record_response_cache(&self, result: &str) {
        let result = match result {
            "hit" => "hit",
            "miss" => "miss",
            _ => "bypass",
        };
        if let Some(counter) = self.response_cache_counters.get(result) {
            counter.inc();
        }
    }

    pub fn record_model_route(&self, task_class: &str, source: &str, fallback: bool) {
        let task_class = match task_class {
            "auto" => "auto",
            "code" => "code",
            "conversation" => "conversation",
            "math" => "math",
            "vision" => "vision",
            "compaction" => "compaction",
            "critique" => "critique",
            _ => "unknown",
        };
        let source = match source {
            "explicit" => "explicit",
            "task_class" => "task_class",
            "default" => "default",
            _ => "unknown",
        };
        let fallback = if fallback { "true" } else { "false" };
        if let Some(counter) = self
            .model_route_counters
            .get(&(task_class, source, fallback))
        {
            counter.inc();
        }
    }

    pub fn record_model_provider_route(&self, provider: &str, result: &str) {
        let provider = match provider.to_ascii_lowercase().as_str() {
            "anthropic" => "anthropic",
            "openai" => "openai",
            "azure" | "azure-openai" => "azure",
            "bedrock" | "aws-bedrock" => "bedrock",
            "vertex" | "vertex-ai" | "google" => "vertex",
            "ollama" => "ollama",
            "lmstudio" | "lm-studio" => "lmstudio",
            "poemai" | "poem" => "poemai",
            _ => "other",
        };
        let result = match result {
            "selected" => "selected",
            "success" => "success",
            "fallback" => "fallback",
            "partial_failure" => "partial_failure",
            _ => return,
        };
        if let Some(counter) = self.model_provider_route_counters.get(&(provider, result)) {
            counter.inc();
        }
    }

    fn record_mcp_blocking_admission(&self, outcome: MetricOutcome, wait_seconds: f64) {
        if let Some(counter) = self.mcp_blocking_admission_counters.get(&outcome) {
            counter.inc();
        }
        if let Some(histogram) = self.mcp_blocking_wait_histograms.get(&outcome) {
            histogram.observe(wait_seconds);
        }
    }

    fn guard(
        self: &Arc<Self>,
        operation: MetricOperation,
        active_gauge: Option<Arc<Gauge>>,
    ) -> RuntimeMetricGuard {
        if let Some(gauge) = &active_gauge {
            gauge.inc();
        }
        RuntimeMetricGuard {
            metrics: Arc::clone(self),
            operation,
            active_gauge,
            started: Instant::now(),
            outcome: MetricOutcome::Error,
        }
    }

    /// 渲染为 Prometheus 文本格式。
    pub fn render_prometheus(&self) -> String {
        PrometheusExporter::new(self.registry.clone()).export()
    }

    pub(crate) fn snapshot_samples(&self) -> Vec<MetricSample> {
        self.registry.collect()
    }

    fn record(&self, operation: MetricOperation, outcome: MetricOutcome, seconds: f64) {
        let Some(metrics) = self.operations.get(&operation) else {
            return;
        };
        if let Some(counter) = metrics.counters.get(&outcome) {
            counter.inc();
        }
        if let Some(histogram) = metrics.histograms.get(&outcome) {
            histogram.observe(seconds);
        }
    }
}

pub struct McpBlockingProviderGuard {
    active: Arc<Gauge>,
}

impl Drop for McpBlockingProviderGuard {
    fn drop(&mut self) {
        self.active.dec();
    }
}

impl Default for RuntimeMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// RAII 运行时指标计时器；未显式设置的路径按 `error` 归类。
pub struct RuntimeMetricGuard {
    metrics: Arc<RuntimeMetrics>,
    operation: MetricOperation,
    active_gauge: Option<Arc<Gauge>>,
    started: Instant,
    outcome: MetricOutcome,
}

/// 每回合 E2E、TTFT 和工具调用计数指标的 RAII 记录器。
pub struct RuntimeTurnGuard {
    metrics: Arc<RuntimeMetrics>,
    started: Instant,
    first_token_recorded: bool,
    tool_calls: u64,
}

impl RuntimeTurnGuard {
    /// 在第一个模型可见的流式 delta 时记录一次 TTFT。
    pub fn mark_first_token(&mut self) {
        if !self.first_token_recorded {
            self.metrics
                .record_turn_ttft_ms(self.started.elapsed().as_secs_f64() * 1000.0);
            self.first_token_recorded = true;
        }
    }

    pub fn add_tool_calls(&mut self, count: usize) {
        self.tool_calls = self.tool_calls.saturating_add(count as u64);
    }
}

impl Drop for RuntimeTurnGuard {
    fn drop(&mut self) {
        self.metrics
            .record_turn_e2e_ms(self.started.elapsed().as_secs_f64() * 1000.0);
        self.metrics.record_turn_tool_calls(self.tool_calls);
    }
}

impl RuntimeMetricGuard {
    /// 标记当前操作成功完成。
    pub fn mark_ok(&mut self) {
        self.outcome = MetricOutcome::Ok;
    }

    /// 标记当前操作被取消。
    pub fn mark_cancelled(&mut self) {
        self.outcome = MetricOutcome::Cancelled;
    }

    /// 标记当前操作超时。
    pub fn mark_timed_out(&mut self) {
        self.outcome = MetricOutcome::TimedOut;
    }

    /// 标记当前操作失败。
    pub fn mark_error(&mut self) {
        self.outcome = MetricOutcome::Error;
    }
}

impl Drop for RuntimeMetricGuard {
    fn drop(&mut self) {
        self.metrics.record(
            self.operation,
            self.outcome,
            self.started.elapsed().as_secs_f64(),
        );
        if let Some(gauge) = &self.active_gauge {
            gauge.dec();
        }
    }
}

fn outcome_labels(outcome: MetricOutcome) -> MetricLabels {
    let mut labels = MetricLabels::new();
    labels.insert("outcome".to_string(), outcome.as_str().to_string());
    labels
}

/// 返回进程级共享运行时指标实例。
pub fn runtime_metrics() -> &'static Arc<RuntimeMetrics> {
    static RUNTIME_METRICS: OnceLock<Arc<RuntimeMetrics>> = OnceLock::new();
    RUNTIME_METRICS.get_or_init(|| Arc::new(RuntimeMetrics::new()))
}

/// 导出进程级运行时指标的 Prometheus 文本。
pub fn render_prometheus_metrics() -> String {
    runtime_metrics().render_prometheus()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_low_cardinality_query_metrics() {
        let metrics = Arc::new(RuntimeMetrics::new());
        {
            let mut guard = metrics.query_guard();
            guard.mark_ok();
        }
        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_query_total{outcome=\"ok\"} 1"));
        assert!(rendered.contains("poem_query_duration_seconds_count{outcome=\"ok\"} 1"));
        assert!(rendered.contains("poem_active_queries 0"));
    }

    #[test]
    fn distinguishes_cancelled_and_timed_out_outcomes() {
        let metrics = Arc::new(RuntimeMetrics::new());
        {
            let mut guard = metrics.provider_guard();
            guard.mark_cancelled();
        }
        {
            let mut guard = metrics.mcp_guard();
            guard.mark_timed_out();
        }
        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_provider_request_total{outcome=\"cancelled\"} 1"));
        assert!(rendered.contains("poem_mcp_request_total{outcome=\"timed_out\"} 1"));
    }

    #[test]
    fn exports_mcp_blocking_admission_metrics() {
        let metrics = Arc::new(RuntimeMetrics::new());
        metrics.record_mcp_blocking_admission_ok(0.01);
        metrics.record_mcp_blocking_admission_timed_out(0.25);
        {
            let _guard = metrics.mcp_blocking_provider_guard();
            assert!(
                metrics
                    .render_prometheus()
                    .contains("poem_mcp_blocking_provider_active 1")
            );
        }
        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_mcp_blocking_admission_total{outcome=\"ok\"} 1"));
        assert!(rendered.contains("poem_mcp_blocking_admission_total{outcome=\"timed_out\"} 1"));
        assert!(
            rendered.contains("poem_mcp_blocking_admission_wait_seconds_count{outcome=\"ok\"} 1")
        );
        assert!(rendered.contains("poem_mcp_blocking_provider_active 0"));
    }

    #[test]
    fn exports_provider_token_usage_with_fixed_labels() {
        let metrics = RuntimeMetrics::new();
        metrics.record_provider_usage(100, 25, 10, 40);
        metrics.record_provider_usage(3, 2, 0, 5);

        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_provider_tokens_total{type=\"input\"} 103"));
        assert!(rendered.contains("poem_provider_tokens_total{type=\"output\"} 27"));
        assert!(rendered.contains("poem_provider_tokens_total{type=\"cache_creation\"} 10"));
        assert!(rendered.contains("poem_provider_tokens_total{type=\"cache_read\"} 45"));
    }

    #[test]
    fn exports_cache_and_route_metrics_with_bounded_labels() {
        let metrics = RuntimeMetrics::new();
        metrics.record_response_cache("hit");
        metrics.record_response_cache("arbitrary-user-value");
        metrics.record_model_route("code", "task_class", false);
        metrics.record_model_route("arbitrary-user-value", "other", true);
        metrics.record_model_provider_route("ollama", "selected");
        metrics.record_model_provider_route("custom-provider", "fallback");

        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_response_cache_total{result=\"hit\"} 1"));
        assert!(rendered.contains("poem_response_cache_total{result=\"bypass\"} 1"));
        assert!(rendered.contains(
            "poem_model_route_total{fallback=\"false\",source=\"task_class\",task_class=\"code\"} 1"
        ));
        assert!(rendered.contains(
            "poem_model_route_total{fallback=\"true\",source=\"unknown\",task_class=\"unknown\"} 1"
        ));
        assert!(rendered.contains(
            "poem_model_provider_route_total{provider=\"ollama\",result=\"selected\"} 1"
        ));
        assert!(
            rendered.contains(
                "poem_model_provider_route_total{provider=\"other\",result=\"fallback\"} 1"
            )
        );
        assert!(!rendered.contains("arbitrary-user-value"));
    }

    #[test]
    fn turn_guard_records_ttft_e2e_and_tool_count_once() {
        let metrics = Arc::new(RuntimeMetrics::new());
        {
            let mut guard = metrics.turn_guard();
            guard.mark_first_token();
            guard.mark_first_token();
            guard.add_tool_calls(2);
            guard.add_tool_calls(1);
        }
        let rendered = metrics.render_prometheus();
        assert!(rendered.contains("poem_turn_ttft_ms_count 1"));
        assert!(rendered.contains("poem_turn_e2e_ms_count 1"));
        assert!(rendered.contains("poem_turn_tool_calls_count 1"));
        assert!(rendered.contains("poem_turn_tool_calls_sum 3"));
    }
}
