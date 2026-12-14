//! 上下文使用审计命令。

use crate::{CliContext, CliError, compact};
use poem_i18n::t;
use poem_protocol::{Message, MessageRole};

const TOKEN_ESTIMATE_DIVISOR: usize = 4;

/// 渲染 `/context`。
///
/// TS 交互路径会渲染 `ContextVisualization`；TS 非交互路径会通过
/// `collectContextData()` -> `formatContextAsMarkdownTable()` 输出 Markdown。Rust
/// 该命令从共享的持久化 effective-history 状态读取当前模型可见消息，并输出本地
/// token 估算；自动压缩、模型摘要和 microcompact 由 core 查询链执行。没有 transcript
/// 时必须 fail-closed，避免把配置快照伪装成上下文分析。
pub fn render_context(context: &CliContext) -> Result<String, CliError> {
    let messages = compact::load_session_messages_for_compact(context)?;
    if messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.context.noResumableMessages"),
        });
    }
    let snapshot = ContextUsageSnapshot::from_context_and_messages(context, &messages);
    Ok(snapshot.render_markdown())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContextUsageSnapshot {
    model: String,
    max_tokens: u64,
    total_tokens: u64,
    message_count: usize,
    meta_message_count: usize,
    user: RoleUsage,
    assistant: RoleUsage,
    system: RoleUsage,
    tool_use_tokens: u64,
    tool_result_tokens: u64,
    plugin_count: usize,
    configured_mcp_server_count: usize,
    attached_mcp_manager: bool,
    auto_compact_enabled: bool,
}

impl ContextUsageSnapshot {
    fn from_context_and_messages(context: &CliContext, messages: &[Message]) -> Self {
        let mut snapshot = Self {
            model: configured_model(context),
            max_tokens: context_window_tokens(context),
            total_tokens: 0,
            message_count: messages.len(),
            meta_message_count: messages.iter().filter(|message| message.is_meta).count(),
            user: RoleUsage::default(),
            assistant: RoleUsage::default(),
            system: RoleUsage::default(),
            tool_use_tokens: 0,
            tool_result_tokens: 0,
            plugin_count: context.plugins.len(),
            configured_mcp_server_count: context.runtime_config.project.mcp_servers.len(),
            attached_mcp_manager: context.mcp_server_manager.is_some(),
            auto_compact_enabled: context
                .runtime_config
                .project
                .auto_compact_enabled
                .unwrap_or(true),
        };

        for message in messages {
            let tokens = estimate_message_tokens(message);
            snapshot.total_tokens = snapshot.total_tokens.saturating_add(tokens);
            match message.role {
                MessageRole::User => snapshot.user.add(tokens),
                MessageRole::Assistant => snapshot.assistant.add(tokens),
                MessageRole::System => snapshot.system.add(tokens),
            }
            for block in &message.content {
                match block {
                    poem_protocol::ContentBlock::ToolUse {
                        name, input_json, ..
                    } => {
                        snapshot.tool_use_tokens = snapshot.tool_use_tokens.saturating_add(
                            estimate_text_tokens(name) + estimate_text_tokens(input_json),
                        );
                    }
                    poem_protocol::ContentBlock::ToolResult { content, .. } => {
                        snapshot.tool_result_tokens = snapshot
                            .tool_result_tokens
                            .saturating_add(estimate_text_tokens(content));
                    }
                    poem_protocol::ContentBlock::ToolResultBlocks { content, .. } => {
                        let tokens = content
                            .iter()
                            .map(|block| estimate_text_tokens(&format!("{block:?}")))
                            .sum::<u64>();
                        snapshot.tool_result_tokens =
                            snapshot.tool_result_tokens.saturating_add(tokens);
                    }
                    _ => {}
                }
            }
        }

        snapshot
    }

    fn render_markdown(&self) -> String {
        let percent = percentage(self.total_tokens, self.max_tokens);
        let free_tokens = self.max_tokens.saturating_sub(self.total_tokens);
        let mut lines = vec![
            "## Context Usage".to_string(),
            String::new(),
            format!("**Model:** {}", self.model),
            format!(
                "**Tokens:** {} / {} ({percent:.1}%)",
                format_tokens(self.total_tokens),
                format_tokens(self.max_tokens)
            ),
            String::new(),
            format!(
                "analysis_scope=persisted-effective-history; token_counter=local-estimate; runtime_auto_compact={}; model_summary_compaction=available; staged_microcompact=available",
                self.auto_compact_enabled
            ),
            String::new(),
            "### Estimated usage by category".to_string(),
            String::new(),
            "| Category | Estimated tokens | Share |".to_string(),
            "|---|---:|---:|".to_string(),
            format_category("Messages", self.total_tokens, self.max_tokens),
            format_category("User messages", self.user.tokens, self.max_tokens),
            format_category("Assistant messages", self.assistant.tokens, self.max_tokens),
            format_category("System/meta messages", self.system.tokens, self.max_tokens),
            format_category("Tool use blocks", self.tool_use_tokens, self.max_tokens),
            format_category("Tool result blocks", self.tool_result_tokens, self.max_tokens),
            format_category("Free space", free_tokens, self.max_tokens),
            String::new(),
            "### Message breakdown".to_string(),
            String::new(),
            "| Role | Count | Estimated tokens |".to_string(),
            "|---|---:|---:|".to_string(),
            self.user.render_row("user"),
            self.assistant.render_row("assistant"),
            self.system.render_row("system"),
            format!("| meta | {} | included above |", self.meta_message_count),
            String::new(),
            "### Runtime sections".to_string(),
            String::new(),
            format!("- Messages: {} loaded from legacy resumable transcript", self.message_count),
            format!("- Plugins: {} configured in CLI snapshot", self.plugin_count),
            format!(
                "- MCP servers: {} configured; manager_attached={}",
                self.configured_mcp_server_count, self.attached_mcp_manager
            ),
            "- System prompt, memory files, skills, custom agents, and individual compact slices are included only when present in persisted effective history; this estimate does not query provider-side token counting".to_string(),
            "- Output format: non-interactive Markdown context visualization".to_string(),
        ];
        let facts = poem_agent::builtin_prompt_catalog::PromptContext::default()
            .fact("event:native_context_audit");
        let guidance = poem_agent::builtin_prompt_catalog::assemble_with_context(
            &self.model,
            "scenario",
            "context_audit",
            "standard",
            3_500,
            &facts,
        );
        if !guidance.text.is_empty() {
            lines.push(String::new());
            lines.push(
                guidance
                    .text
                    .lines()
                    .filter(|line| !line.starts_with("### Source: "))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        lines.push(String::new());
        lines.join("\n")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RoleUsage {
    count: usize,
    tokens: u64,
}

impl RoleUsage {
    fn add(&mut self, tokens: u64) {
        self.count += 1;
        self.tokens = self.tokens.saturating_add(tokens);
    }

    fn render_row(&self, role: &str) -> String {
        format!(
            "| {role} | {} | {} |",
            self.count,
            format_tokens(self.tokens)
        )
    }
}

fn configured_model(context: &CliContext) -> String {
    context
        .runtime_config
        .project
        .api
        .model
        .clone()
        .or_else(|| context.config.get("model").cloned())
        .unwrap_or_else(|| poem_utils::model_registry::default_model_id().to_string())
}

pub(crate) fn context_window_tokens(context: &CliContext) -> u64 {
    context
        .runtime_config
        .project
        .api
        .context_window
        .filter(|value| *value > 0)
        .map(u64::from)
        .unwrap_or_else(|| {
            poem_core::real_loop::configured_context_window(&configured_model(context)) as u64
        })
}

/// 切换模型后，把运行期生效的 context_window / max_tokens 重算为新模型的值。
///
/// TUI 模型选择器、`/model <name>` 与 GUI 切换路径共用本函数，保证行为一致。
/// 只修改内存中的 `runtime_config`，不写回配置文件中的全局显式值；
/// 每次切换都从能力表重算，因此 A→B→A 切回时等于 A 的能力表值。
/// 未知模型使用 `poem_core::model_capabilities` 中的保守默认值。
pub(crate) fn apply_switched_model_limits(context: &mut CliContext, model: &str) {
    // CLI 侧没有按模型保存的数值键（GUI 档案的 model_settings 由 GUI 路径另行处理），
    // 因此这里只使用能力表。
    let limits = poem_core::model_capabilities::resolve_switched_model_limits(model, None, None);
    let api = &mut context.runtime_config.project.api;
    api.context_window = u32::try_from(limits.context_window).ok();
    api.max_tokens = Some(limits.max_output_tokens);
}

fn estimate_message_tokens(message: &Message) -> u64 {
    let mut chars = message.role.as_str().chars().count() + 4;
    for block in &message.content {
        chars += match block {
            poem_protocol::ContentBlock::Text { text } => text.chars().count(),
            poem_protocol::ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => id.as_str().chars().count() + name.chars().count() + input_json.chars().count(),
            poem_protocol::ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } => tool_use_id.as_str().chars().count() + content.chars().count(),
            poem_protocol::ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                ..
            } => {
                tool_use_id.as_str().chars().count()
                    + content
                        .iter()
                        .map(|block| format!("{block:?}").chars().count())
                        .sum::<usize>()
            }
            poem_protocol::ContentBlock::Image {
                media_type, data, ..
            }
            | poem_protocol::ContentBlock::Audio { media_type, data }
            | poem_protocol::ContentBlock::Document { media_type, data } => {
                data.chars().count() + media_type.chars().count()
            }
            poem_protocol::ContentBlock::Thinking { thinking, .. } => thinking.chars().count(),
        };
    }
    estimate_chars_tokens(chars)
}

fn estimate_text_tokens(text: &str) -> u64 {
    estimate_chars_tokens(text.chars().count())
}

fn estimate_chars_tokens(chars: usize) -> u64 {
    chars.div_ceil(TOKEN_ESTIMATE_DIVISOR).max(1) as u64
}

fn percentage(tokens: u64, max_tokens: u64) -> f64 {
    if max_tokens == 0 {
        0.0
    } else {
        (tokens as f64 / max_tokens as f64) * 100.0
    }
}

fn format_category(label: &str, tokens: u64, max_tokens: u64) -> String {
    format!(
        "| {label} | {} | {:.1}% |",
        format_tokens(tokens),
        percentage(tokens, max_tokens)
    )
}

fn format_tokens(tokens: u64) -> String {
    let text = tokens.to_string();
    let mut out = String::new();
    for (index, ch) in text.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ProjectConfig, ResolvedConfig};
    use poem_protocol::{ContentBlock, ToolUseId};

    #[test]
    fn context_fails_closed_without_transcript_messages() {
        let mut context = CliContext::snapshot();
        context.sessions.clear();
        context.config.remove("currentSessionId");
        context.config.remove("sessionId");
        let error = render_context(&context).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("context: no resumable session messages"));
        assert!(message.contains("TS /context analyzes model-visible messages"));
        assert!(!message.contains("sessions_snapshot"));
        assert!(!message.contains("workspace="));
    }

    #[test]
    fn context_renders_noninteractive_markdown_approximation_from_transcript() {
        let mut project = ProjectConfig::default();
        project.api.model = Some("claude-sonnet-test".to_string());
        project.api.max_tokens = Some(1000);
        let mut context = CliContext::from_runtime_config(ResolvedConfig::new(project, Vec::new()));
        context.plugins = vec!["core-tools".to_string(), "demo-plugin".to_string()];
        let messages = vec![
            Message::text(MessageRole::User, "hello context"),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: ToolUseId::new("toolu_context").unwrap(),
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"src/main.rs"}"#.to_string(),
                }],
            ),
            Message::text(MessageRole::User, "meta").with_meta(true),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: ToolUseId::new("toolu_context").unwrap(),
                    content: "file contents".to_string(),
                    is_error: false,
                }],
            ),
        ];

        let output =
            ContextUsageSnapshot::from_context_and_messages(&context, &messages).render_markdown();
        assert!(output.starts_with("## Context Usage"));
        assert!(output.contains("**Model:** claude-sonnet-test"));
        assert!(output.contains("**Tokens:**"));
        assert!(output.contains("### Estimated usage by category"));
        assert!(output.contains("| Messages |"));
        assert!(output.contains("| user | 3 |"));
        assert!(output.contains("| assistant |"));
        assert!(output.contains("| meta | 1 | included above |"));
        assert!(output.contains("analysis_scope=persisted-effective-history"));
        assert!(output.contains("runtime_auto_compact=true"));
        assert!(output.contains("model_summary_compaction=available"));
        assert!(output.contains("Plugins: 2 configured"));
        assert!(output.contains("MCP servers: 0 configured"));
    }

    #[test]
    fn context_snapshot_counts_roles_and_tool_blocks() {
        let context = CliContext::snapshot();
        let messages = vec![
            Message::text(MessageRole::System, "system prompt"),
            Message::text(MessageRole::User, "hello"),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: ToolUseId::new("toolu_x").unwrap(),
                    name: "Bash".to_string(),
                    input_json: r#"{"command":"cargo test"}"#.to_string(),
                }],
            ),
        ];
        let snapshot = ContextUsageSnapshot::from_context_and_messages(&context, &messages);
        assert_eq!(snapshot.message_count, 3);
        assert_eq!(snapshot.system.count, 1);
        assert_eq!(snapshot.user.count, 1);
        assert_eq!(snapshot.assistant.count, 1);
        assert!(snapshot.tool_use_tokens > 0);
        assert!(snapshot.total_tokens >= snapshot.tool_use_tokens);
    }
    #[test]
    fn switching_model_recomputes_effective_limits_from_capability_table() {
        let mut project = ProjectConfig::default();
        project.api.model = Some("claude-opus-4-6".to_string());
        let mut context = CliContext::from_runtime_config(ResolvedConfig::new(project, Vec::new()));

        // A(opus-4-6) -> B(sonnet-4-6): 生效值等于 B 的能力表值
        apply_switched_model_limits(&mut context, "claude-sonnet-4-6");
        assert_eq!(context.runtime_config.project.api.max_tokens, Some(8_000));
        assert_eq!(
            context.runtime_config.project.api.context_window,
            Some(poem_core::STANDARD_CONTEXT_WINDOW as u32)
        );
        assert_eq!(context_window_tokens(&context), 200_000);

        // B -> A 切回: 等于 A 的能力表值，不残留 B 的值
        apply_switched_model_limits(&mut context, "claude-opus-4-6");
        assert_eq!(context.runtime_config.project.api.max_tokens, Some(64_000));

        // 未知模型走保守默认
        apply_switched_model_limits(&mut context, "vendor-unknown-model");
        assert_eq!(context.runtime_config.project.api.max_tokens, Some(8_192));
        assert_eq!(context_window_tokens(&context), 128_000);
    }

    #[test]
    fn context_audit_uses_input_window_and_model_sources_without_claiming_exact_headroom() {
        for (model, family) in [
            ("gpt-6.1-sol", "gpt"),
            ("claude-sonnet-4-5", "claude"),
            ("deepseek-v3", "claude"),
        ] {
            let mut project = ProjectConfig::default();
            project.api.model = Some(model.into());
            project.api.max_tokens = Some(1_000);
            let mut context =
                CliContext::from_runtime_config(ResolvedConfig::new(project, Vec::new()));
            assert_eq!(
                context_window_tokens(&context),
                poem_core::real_loop::configured_context_window(model) as u64
            );
            context.runtime_config.project.api.context_window = Some(32_768);
            assert_eq!(context_window_tokens(&context), 32_768);
            let snapshot = ContextUsageSnapshot::from_context_and_messages(
                &context,
                &[Message::text(
                    MessageRole::User,
                    "Inspect the actual context",
                )],
            );
            assert_eq!(snapshot.max_tokens, 32_768);
            let output = snapshot.render_markdown();
            assert!(output.contains("api.max_tokens"));
            assert!(output.contains("persisted effective-history"));
            assert!(!output.contains("### Source:"));
            assert_eq!(
                poem_agent::builtin_prompt_catalog::source_family(
                    model,
                    "scenario",
                    "context_audit"
                ),
                family
            );
            assert!(
                poem_agent::builtin_prompt_catalog::scenario_with_context(
                    model,
                    "context_audit",
                    &Default::default()
                )
                .is_empty()
            );
        }
    }
}
