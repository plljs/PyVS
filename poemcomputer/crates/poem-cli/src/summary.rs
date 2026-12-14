//! 会话摘要命令。

use crate::{CliContext, CliError};
use poem_i18n::t;

/// 渲染摘要命令输出。
///
/// 旧版 `src/commands/summary/index.js` 是隐藏禁用 stub。Rust 不能把内存计数
/// `sessions/plugins/mcp_servers` 冒充为会话摘要。
pub fn render_summary(_context: &CliContext) -> Result<String, CliError> {
    Err(CliError::Config {
        reason: t("cli.summary.disabledStub"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_fails_closed_like_ts_hidden_stub() {
        let context = CliContext::snapshot();
        let error = render_summary(&context).unwrap_err();
        assert!(error.to_string().contains("disabled hidden stub"));
        assert!(!error.to_string().contains("summary: snapshot"));
    }
}
