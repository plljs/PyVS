//! 费用模块。

use crate::cli_accounting::{collect_local_transcript_usage, estimated_cost_usd};
use crate::{CliContext, CliError};
use poem_i18n::t;
/// 渲染 cost 命令输出。
///
/// 旧版 `/cost` 读取进程内 `cost-tracker`（含 per-model、时长、changed lines、订阅超额）。
/// Rust CLI 在无活跃 TUI `CostTracker` 时输出**本地 JSONL usage + 默认定价估算**；
/// 不伪造订阅限额或 wall-clock 时长。
pub fn render_cost(context: &CliContext) -> Result<String, CliError> {
    let model = context.config.get("model").cloned().unwrap_or_else(|| {
        context
            .runtime_config
            .project
            .api
            .model
            .clone()
            .unwrap_or_else(|| "unknown".to_string())
    });
    let local = collect_local_transcript_usage(context);
    let ack = context
        .runtime_config
        .project
        .has_acknowledged_cost_threshold;

    let mut lines = vec![
        t("cli.cost.title"),
        t("cli.cost.tsEquivalent"),
        String::new(),
        format!("workspace={}", context.workspace_root.to_string_lossy()),
        format!("model={model}"),
        format!("has_acknowledged_cost_threshold={ack}"),
        format!(
            "session_jsonl_files_scanned={}",
            local.session_files_scanned
        ),
        format!("usage_events={}", local.usage_events),
        format!("input_tokens={}", local.input_tokens),
        format!("output_tokens={}", local.output_tokens),
        format!("total_tokens={}", local.total_tokens()),
    ];

    if local.usage_events > 0 {
        let usd = estimated_cost_usd(&model, &local);
        lines.push(format!("estimated_total_cost_usd={usd:.4}"));
        lines.push(
            "note=TUI REPL maintains live CostTracker during query; use interactive session for session-accurate running total"
                .to_string(),
        );
    } else {
        lines.push("estimated_total_cost_usd=n/a".to_string());
        lines.push(
            "note=no usage events in scanned JSONL; will not fabricate cost from session snapshot count or fixed rates without usage"
                .to_string(),
        );
    }

    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_renders_read_only_local_estimate_without_fail_closed() {
        let context = CliContext::snapshot();
        let output = render_cost(&context).unwrap();
        assert!(output.contains("PoemAI cost (CLI read-only)"));
        assert!(output.contains("cost-tracker"));
        assert!(!output.contains("cost: fail-closed"));
    }
}
