//! CLI 只读用量/统计/费用摘要（对齐 TS 数据边界，不伪造账户 API）。

use crate::CliContext;
use poem_core::cost::default_pricing;
use poem_core::{CostTracker, ModelUsage};
use poem_session::legacy_project::LegacyProjectSessionStore;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// 从磁盘 JSONL 汇总的本地 token 用量。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalTranscriptUsage {
    /// 扫描到的会话文件数。
    pub session_files_scanned: usize,
    /// 解析到的 usage 事件条数。
    pub usage_events: usize,
    /// 累计输入 token。
    pub input_tokens: u64,
    /// 累计输出 token。
    pub output_tokens: u64,
}

impl LocalTranscriptUsage {
    /// 总 token。
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// 扫描工作区与 legacy projects 目录中的 usage 行。
pub fn collect_local_transcript_usage(context: &CliContext) -> LocalTranscriptUsage {
    let mut usage = LocalTranscriptUsage::default();
    let mut paths = Vec::new();

    let poemai_sessions =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions");
    collect_jsonl_paths(&poemai_sessions, &mut paths);

    if let Some(config_home) = legacy_config_home() {
        let store = LegacyProjectSessionStore::new(&config_home);
        let project_dir = store.project_dir(&context.workspace_root);
        collect_jsonl_paths(&project_dir, &mut paths);
    }

    for path in paths {
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() == 0 {
                continue;
            }
        }
        usage.session_files_scanned += 1;
        accumulate_usage_from_jsonl(&path, &mut usage);
    }

    usage
}

/// 用默认模型定价估算费用（与 TUI `CostTracker` 默认定价一致）。
pub fn estimated_cost_usd(model: &str, usage: &LocalTranscriptUsage) -> f64 {
    let mut tracker = CostTracker::new();
    let model_usage = ModelUsage::new(usage.input_tokens, usage.output_tokens);
    tracker.register_pricing(model, default_pricing(model));
    tracker.record_usage(model, &model_usage);
    tracker.total_cost()
}

fn legacy_config_home() -> Option<PathBuf> {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
}

fn collect_jsonl_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(path);
        }
    }
}

fn accumulate_usage_from_jsonl(path: &Path, usage: &mut LocalTranscriptUsage) {
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    let reader = BufReader::new(file);
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((input, output)) = parse_usage_from_line(trimmed) {
            usage.usage_events += 1;
            usage.input_tokens += input;
            usage.output_tokens += output;
        }
    }
}

fn parse_usage_from_line(line: &str) -> Option<(u64, u64)> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
        let record = match value.get("type").and_then(|v| v.as_str()) {
            Some("usage") => Some(&value),
            Some("assistant") => value
                .get("message")
                .and_then(|message| message.get("usage")),
            _ => None,
        };
        if let Some(record) = record {
            let input = record
                .get("input_tokens")
                .or_else(|| record.get("inputTokens"))
                .and_then(|v| v.as_u64())?;
            let output = record
                .get("output_tokens")
                .or_else(|| record.get("outputTokens"))
                .and_then(|v| v.as_u64())?;
            return Some((input, output));
        }
        return None;
    }
    if line.contains("input=") && line.contains("output=") {
        let mut input = None;
        let mut output = None;
        for part in line.split(';') {
            let part = part.trim();
            if let Some(rest) = part.strip_prefix("input=") {
                input = rest.parse().ok();
            } else if let Some(rest) = part.strip_prefix("output=") {
                output = rest.parse().ok();
            }
        }
        if let (Some(i), Some(o)) = (input, output) {
            return Some((i, o));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_usage_from_rust_transcript_entry_text() {
        assert_eq!(
            parse_usage_from_line("input=100;output=50"),
            Some((100, 50))
        );
    }

    #[test]
    fn parse_usage_from_legacy_json_usage_type() {
        let line = r#"{"type":"usage","input_tokens":10,"output_tokens":5}"#;
        assert_eq!(parse_usage_from_line(line), Some((10, 5)));
    }
    #[test]
    fn local_usage_ignores_message_prose_and_unimplemented_result_accounting() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(),concat!(
            "{\"type\":\"usage\",\"input_tokens\":10,\"output_tokens\":5}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":7}}}\n",
            "{\"type\":\"user\",\"message\":\"example;input=9000;output=8000;end\"}\n",
            "{\"type\":\"result\",\"modelUsage\":{\"model\":{\"inputTokens\":90,\"outputTokens\":80}},\"model_usage_since_last_result\":{\"model\":{\"inputTokens\":40,\"outputTokens\":30}},\"result\":\"example;input=7000;output=6000;end\"}\n"
        )).unwrap();
        let mut usage = LocalTranscriptUsage::default();
        accumulate_usage_from_jsonl(file.path(), &mut usage);
        assert_eq!(usage.usage_events, 2);
        assert_eq!((usage.input_tokens, usage.output_tokens), (30, 12));
    }
}
