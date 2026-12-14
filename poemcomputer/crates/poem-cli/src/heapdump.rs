//! 堆转储命令。

use crate::{CliContext, CliError};
use poem_i18n::t_with_params;

/// 渲染堆转储命令输出。
///
/// `context` 是 CLI 上下文。
pub fn render_heapdump(context: &CliContext) -> Result<String, CliError> {
    Err(CliError::Config {
        reason: t_with_params(
            "cli.heapdump.requiresRuntime",
            &[("workspace", &context.workspace_root.display().to_string())],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heapdump_renders() {
        let context = CliContext::snapshot();
        let error = render_heapdump(&context).unwrap_err();
        assert!(error.to_string().contains("will not claim"));
    }
}
