//! 统计模块。

use crate::cli_accounting::collect_local_transcript_usage;
use crate::doctor::{DiagnosticStatus, diagnostic_checks};
use crate::{CliContext, CliError};
use poem_i18n::t;

/// 渲染 stats 命令输出。
///
/// 旧版 `/stats` 打开 React `Stats` + `StatsStore` 进程内指标。
/// Rust CLI 输出 doctor 健康计数 + 本地 JSONL 扫描统计，不伪造 live StatsStore。
pub fn render_stats(context: &CliContext) -> Result<String, CliError> {
    let checks = diagnostic_checks(context);
    let pass = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Pass)
        .count();
    let warn = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Warn)
        .count();
    let fail = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Fail)
        .count();
    let local = collect_local_transcript_usage(context);

    let mut lines = vec![
        t("cli.stats.title"),
        t("cli.stats.tsEquivalent"),
        String::new(),
        format!("workspace={}", context.workspace_root.to_string_lossy()),
        format!("interactive={}", context.interactive),
        format!(
            "mcp_manager_attached={}",
            context.mcp_server_manager.is_some()
        ),
        format!("session_snapshot_count={}", context.sessions.len()),
        format!("doctor_checks_pass={pass} warn={warn} fail={fail}"),
        format!(
            "local_session_jsonl_scanned={}",
            local.session_files_scanned
        ),
        format!("local_usage_events={}", local.usage_events),
        format!("local_total_tokens={}", local.total_tokens()),
    ];
    if !context.tool_read_file_state.cached_paths().is_empty() {
        lines
            .push("tool_read_file_state=non-empty (session file read tracking active)".to_string());
    } else {
        lines.push("tool_read_file_state=empty".to_string());
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_renders_read_only_summary_without_fail_closed() {
        let context = CliContext::snapshot();
        let output = render_stats(&context).unwrap();
        assert!(output.contains("PoemAI stats (CLI read-only)"));
        assert!(output.contains("StatsStore"));
        assert!(!output.contains("stats: fail-closed"));
    }
}
