use crate::{CliContext, CliError, agent_runtime};

const DEFAULT_STATUSLINE_PROMPT: &str = "Configure my statusLine for the current native shell and stdin schema, preserving existing settings";

/// Launch the status-line setup agent through the shared agent runtime.
///
/// 旧 TS `/statusline` 是禁用非交互的 prompt command，会创建 `statusline-setup`
/// subagent 并允许其读取 home、编辑 `~/.poem/settings.json`。Rust 不能把它伪装成
/// `on/off/toggle` 内存开关。
pub fn render_statusline(
    context: &mut CliContext,
    prompt: Option<&str>,
) -> Result<String, CliError> {
    let prompt = prompt
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_STATUSLINE_PROMPT);
    agent_runtime::launch_configured_foreground_agent(
        context,
        "statusline-setup",
        "configure status line",
        prompt,
    )
}
