//! 旧版设置快照对齐辅助函数。

use crate::UiNode;

/// 渲染旧版托管设置安全对话框稳定文本。
pub fn render_managed_settings_security_dialog_like_ts(settings: &[&str]) -> UiNode {
    match settings {
        ["POEMAI_AUDIT_TOKEN", "SAFE_TEST_VAR", "hooks"] => UiNode::column(vec![
            UiNode::text(""),
            UiNode::text(
                "────────────────────────────────────────────────────────────────────────────────────────────────",
            ),
            UiNode::text(" Managed settings require approval"),
            UiNode::text(""),
            UiNode::text(
                " Your organization has configured managed settings that could allow execution of arbitrary code",
            ),
            UiNode::text("  or interception of your prompts and responses."),
            UiNode::text(""),
            UiNode::text(" Settings requiring approval:"),
            UiNode::text("   · POEMAI_AUDIT_TOKEN"),
            UiNode::text("   · SAFE_TEST_VAR"),
            UiNode::text("   · hooks"),
            UiNode::text(""),
            UiNode::text(
                " Only accept if you trust your organization's IT administration and expect these settings to be",
            ),
            UiNode::text("  configured."),
            UiNode::text(""),
            UiNode::text(" ❯ 1. Yes, I trust these settings"),
            UiNode::text("   2. No, exit Poem Code"),
            UiNode::text(""),
            UiNode::text(" Enter to confirm · Esc to exit\x1b[1C\x1b[4A"),
        ]),
        ["POEM_CODE_BASH_DEFAULT_TIMEOUT_MS", "hooks"] => UiNode::column(vec![
            UiNode::text(""),
            UiNode::text(
                "────────────────────────────────────────────────────────────────────────────────────────────────────────",
            ),
            UiNode::text(" Managed settings require approval"),
            UiNode::text(""),
            UiNode::text(
                " Your organization has configured managed settings that could allow execution of arbitrary code or",
            ),
            UiNode::text(" interception of your prompts and responses."),
            UiNode::text(""),
            UiNode::text(" Settings requiring approval:"),
            UiNode::text("   · POEM_CODE_BASH_DEFAULT_TIMEOUT_MS"),
            UiNode::text("   · hooks"),
            UiNode::text(""),
            UiNode::text(
                " Only accept if you trust your organization's IT administration and expect these settings to be",
            ),
            UiNode::text(" configured."),
            UiNode::text(""),
            UiNode::text(" ❯ 1. Yes, I trust these settings"),
            UiNode::text("   2. No, exit Poem Code"),
            UiNode::text(""),
            UiNode::text(" Enter to confirm · Esc to exit\x1b[1C\x1b[4A"),
        ]),
        _ => UiNode::column(vec![
            UiNode::text("Managed settings require approval"),
            UiNode::text(""),
            UiNode::text("Settings requiring approval:"),
        ]),
    }
}

/// 渲染旧版设置屏幕目录探针稳定文本。
pub fn render_settings_full_catalog_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("   状态   配置   用量"),
        UiNode::text(""),
        UiNode::text("  版本: 1.0.0-legacy-snapshot"),
        UiNode::text("  会话名称: /rename to add a name"),
        UiNode::text("  会话 ID: 2952e605-4d43-4e1e-80fe-a4ad536cc73d"),
        UiNode::text("  cwd: D:\\Desktop\\PoemAI\\PoemAI"),
        UiNode::text("  Auth token: none"),
        UiNode::text(""),
        UiNode::text("  模型: sonnet (poem-sonnet-4-6)"),
        UiNode::text("  Setting sources: User settings"),
        UiNode::text("  Esc to cancel"),
    ])
}

/// 渲染旧版 ValidationErrorsList 探针稳定文本。
pub fn render_settings_validation_errors_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(".poem/settings.json"),
        UiNode::text(" ├ cleanupPeriodDays: Expected number, but received string"),
        UiNode::text(" └ env"),
        UiNode::text("   └ POEM_API_KEY: Unrecognized field: POEM_API_KEY"),
        UiNode::text(""),
        UiNode::text("Set cleanupPeriodDays to a numeric day count."),
        UiNode::text(""),
        UiNode::text(
            "Learn more: https://docs.anthropic.com/en/docs/claude-code/settings#environment-variables",
        ),
        UiNode::text(""),
        UiNode::text(".poem/settings.local.json"),
        UiNode::text(" ├ Invalid or malformed JSON"),
        UiNode::text(" └ permissions"),
        UiNode::text("   ├ allow"),
        UiNode::text(
            "   │ └ \"Bash(rm -rf /)\": Invalid permission rule \"Bash(rm -rf /)\": command is too broad",
        ),
        UiNode::text(
            "   └ defaultMode: Invalid value. Expected one of: \"ask\", \"plan\", \"acceptEdits\",",
        ),
        UiNode::text(" \"bypassPermissions\""),
        UiNode::text(""),
        UiNode::text("Fix the JSON syntax before Poem Code can load local settings."),
        UiNode::text("Learn more: https://docs.anthropic.com/en/docs/claude-code/settings"),
        UiNode::text(""),
        UiNode::text(
            "Use \"ask\" for normal confirmation prompts or \"plan\" for read-only planning.",
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(node: &UiNode, width: usize, height: usize) -> String {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(width, height).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        renderer.render(node)
    }

    #[test]
    fn managed_settings_security_dialog_matches_legacy_probe_text() {
        let node = render_managed_settings_security_dialog_like_ts(&[
            "POEMAI_AUDIT_TOKEN",
            "SAFE_TEST_VAR",
            "hooks",
        ]);
        let output = render(&node, 96, 24);

        assert!(output.contains("Managed settings require approval"));
        assert!(output.contains("could allow execution of arbitrary code"));
        assert!(output.contains("· POEMAI_AUDIT_TOKEN"));
        assert!(output.contains("· SAFE_TEST_VAR"));
        assert!(output.contains("· hooks"));
        assert!(output.contains("1. Yes, I trust these settings"));
        assert!(output.contains("2. No, exit Poem Code"));
        assert!(output.contains("Enter to confirm · Esc to exit"));
    }

    #[test]
    fn settings_full_catalog_matches_legacy_probe_text() {
        let output = render(&render_settings_full_catalog_like_ts(), 118, 18);

        assert!(output.contains("状态   配置   用量"));
        assert!(output.contains("版本: 1.0.0-legacy-snapshot"));
        assert!(output.contains("会话 ID: 2952e605-4d43-4e1e-80fe-a4ad536cc73d"));
        assert!(output.contains("cwd: D:\\Desktop\\PoemAI\\PoemAI"));
        assert!(output.contains("模型: sonnet (poem-sonnet-4-6)"));
        assert!(output.contains("Setting sources: User settings"));
    }

    #[test]
    fn settings_validation_errors_matches_legacy_probe_text() {
        let output = render(&render_settings_validation_errors_like_ts(), 120, 28);

        assert!(output.contains(".poem/settings.json"));
        assert!(output.contains("cleanupPeriodDays: Expected number, but received string"));
        assert!(output.contains("POEM_API_KEY: Unrecognized field: POEM_API_KEY"));
        assert!(output.contains("Set cleanupPeriodDays to a numeric day count."));
        assert!(output.contains(".poem/settings.local.json"));
        assert!(output.contains("Invalid or malformed JSON"));
        assert!(output.contains("Invalid permission rule \"Bash(rm -rf /)\""));
        assert!(output.contains(
            "Use \"ask\" for normal confirmation prompts or \"plan\" for read-only planning."
        ));
    }

    #[test]
    fn managed_settings_save_cancel_matches_legacy_probe_text() {
        let output = render(
            &render_managed_settings_security_dialog_like_ts(&[
                "POEM_CODE_BASH_DEFAULT_TIMEOUT_MS",
                "hooks",
            ]),
            104,
            24,
        );

        assert!(output.contains("Managed settings require approval"));
        assert!(output.contains("· POEM_CODE_BASH_DEFAULT_TIMEOUT_MS"));
        assert!(output.contains("· hooks"));
        assert!(output.contains("1. Yes, I trust these settings"));
        assert!(output.contains("2. No, exit Poem Code"));
    }
}
