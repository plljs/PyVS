//! 退出命令。

use crate::CliContext;

/// 渲染退出命令输出。
///
/// `context` 是 CLI 上下文。
pub fn render_exit(context: &mut CliContext) -> String {
    context.cancelled = true;
    "exit: ok".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_sets_cancelled() {
        let mut context = CliContext::snapshot();
        assert!(!context.cancelled);
        let output = render_exit(&mut context);
        assert_eq!(output, "exit: ok");
        assert!(context.cancelled);
    }
}
