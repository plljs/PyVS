use crate::{CliContext, CliError};

const DEPRECATED_OUTPUT_STYLE_MESSAGE: &str = "/output-style has been deprecated. Use /config to change your output style, or set it in your settings file. Changes take effect on the next session.";

/// 渲染 output-style 命令输出。
///
/// 旧 TS `/output-style` 已废弃，只显示系统提示。Rust 不能继续把它作为即时
/// `output_style` 内存开关，否则会制造与旧版不一致的假状态。
pub fn render_output_style(
    context: &mut CliContext,
    style: Option<&str>,
) -> Result<String, CliError> {
    let _ = (context, style);
    Ok(DEPRECATED_OUTPUT_STYLE_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;

    #[test]
    fn output_style_reports_ts_deprecation_without_mutating_config() {
        let mut context = CliContext::snapshot();
        let output = render_output_style(&mut context, Some("json")).unwrap();

        assert_eq!(output, DEPRECATED_OUTPUT_STYLE_MESSAGE);
        assert!(output.contains("Use /config to change your output style"));
        assert_eq!(context.config.get("output_style"), None);
        assert!(!output.contains("output_style: json"));
    }
}
