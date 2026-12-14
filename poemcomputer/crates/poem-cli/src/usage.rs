use crate::cli_accounting::{collect_local_transcript_usage, estimated_cost_usd};
use crate::{CliContext, CliError};

pub fn render_usage_explanation(context: &CliContext) -> Result<String, CliError> {
    crate::diagnostic_assist::render(
        context,
        crate::diagnostic_assist::DiagnosticKind::UsageExplain,
        "Explain the observed local workspace transcript token accounting and its limits. Use the supplied aggregate facts; do not infer account quotas, component allocations, cache weights or subscription billing.",
    )
}

/// 渲染 usage 命令输出。
///
/// 旧版 `/usage` 打开 React/Ink `Settings` 并定位到 `Usage` tab（账号订阅与产品限额）。
/// Rust CLI 输出**本地 transcript usage 汇总**；无用量时说明未扫描到数据，不伪造 API 限额。
pub fn render_usage(context: &CliContext) -> Result<String, CliError> {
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
    let mut lines = vec![
        poem_i18n::t("cli.usage.title"),
        "TS equivalent: Settings Usage tab (account/subscription); this view is local transcript usage only"
            .to_string(),
        String::new(),
        format!("workspace={}", context.workspace_root.to_string_lossy()),
        format!("pricing_model_for_estimate={model}"),
        String::new(),
        "=== Session Statistics ===".to_string(),
        format!("session_jsonl_files_scanned={}", local.session_files_scanned),
        format!("usage_events_parsed={}", local.usage_events),
        String::new(),
        "=== Token Statistics ===".to_string(),
        format!("input_tokens={}", local.input_tokens),
        format!("output_tokens={}", local.output_tokens),
        format!("total_tokens={}", local.total_tokens()),
        format!("avg_tokens_per_session={:.1}", if local.session_files_scanned > 0 {
            local.total_tokens() as f64 / local.session_files_scanned as f64
        } else { 0.0 }),
    ];
    if local.usage_events > 0 {
        lines.push(String::new());
        lines.push("=== Cost Estimate ===".to_string());
        lines.push(format!(
            "estimated_cost_usd={:.4} (default pricing for {model}, not subscription billing)",
            estimated_cost_usd(&model, &local)
        ));
        // Token 效率指标
        let efficiency = if local.input_tokens > 0 {
            (local.output_tokens as f64 / local.input_tokens as f64) * 100.0
        } else {
            0.0
        };
        lines.push(format!(
            "output_efficiency={:.1}% (output/input ratio)",
            efficiency
        ));
    } else {
        lines.push(String::new());
        lines.push(
            "estimated_cost_usd=n/a (no usage events in scanned JSONL; not fabricated from session snapshot count)"
                .to_string(),
        );
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_renders_read_only_local_summary_without_fail_closed() {
        assert!(matches!(
            crate::parse_cli_args(["poem", "usage", "explain"])
                .unwrap()
                .command,
            crate::CliCommand::UsageExplain
        ));
        assert!(matches!(
            crate::parse_cli_args(["poem", "usage"]).unwrap().command,
            crate::CliCommand::Usage
        ));
        assert!(crate::parse_cli_args(["poem", "usage", "explain", "unexpected"]).is_err());
        let context = CliContext::snapshot();
        let output = render_usage(&context).unwrap();
        assert!(output.contains("PoemAI usage (CLI read-only)"));
        assert!(output.contains("Settings Usage tab"));
        assert!(output.contains("session_jsonl_files_scanned="));
        assert!(!output.contains("usage: fail-closed"));
    }
}
