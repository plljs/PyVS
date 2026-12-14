//! 权限系统额外组件。
//!
//! 提供权限解释、调试信息、Worker 标记等功能。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 权限解释。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionExplanation {
    /// 权限类型。
    pub permission_type: String,
    /// 解释文本。
    pub explanation: String,
    /// 风险级别。
    pub risk_level: RiskLevel,
    /// 示例。
    pub examples: Vec<String>,
}

/// 风险级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskLevel {
    /// 低风险。
    Low,
    /// 中风险。
    Medium,
    /// 高风险。
    High,
    /// 危险。
    Critical,
}

impl RiskLevel {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            RiskLevel::Low => TuiColor::Success,
            RiskLevel::Medium => TuiColor::Suggestion,
            RiskLevel::High => TuiColor::Warning,
            RiskLevel::Critical => TuiColor::Error,
        }
    }

    /// 返回默认英文标签，保留向后兼容。
    pub fn label(self) -> &'static str {
        match self {
            RiskLevel::Low => "Low Risk",
            RiskLevel::Medium => "Medium Risk",
            RiskLevel::High => "High Risk",
            RiskLevel::Critical => "Critical",
        }
    }

    /// 返回指定语言的界面标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            RiskLevel::Low => "tui.permission.risk.low",
            RiskLevel::Medium => "tui.permission.risk.medium",
            RiskLevel::High => "tui.permission.risk.high",
            RiskLevel::Critical => "tui.permission.risk.critical",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

impl PermissionExplanation {
    /// 创建。
    pub fn new(
        permission_type: impl Into<String>,
        explanation: impl Into<String>,
        risk_level: RiskLevel,
    ) -> Self {
        Self {
            permission_type: permission_type.into(),
            explanation: explanation.into(),
            risk_level,
            examples: Vec::new(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.permission_type, TextStyle::bold()),
            UiNode::styled_text("  ", TextStyle::default()),
            UiNode::styled_text(
                self.risk_level.label_for_locale(locale),
                TextStyle::color(self.risk_level.color()),
            ),
        ]));
        rows.push(UiNode::styled_text(&self.explanation, TextStyle::default()));

        if !self.examples.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.examples"),
                TextStyle::dim(),
            ));
            for example in &self.examples {
                rows.push(UiNode::styled_text(
                    format!("  • {}", example),
                    TextStyle::default(),
                ));
            }
        }

        UiNode::column(rows)
    }
}

/// 权限调试信息。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionDebugInfo {
    /// 权限类型。
    pub permission_type: String,
    /// 目标。
    pub target: String,
    /// 决策。
    pub decision: String,
    /// 匹配的规则。
    pub matched_rule: Option<String>,
    /// 耗时（毫秒）。
    pub duration_ms: u64,
}

impl PermissionDebugInfo {
    /// 创建。
    pub fn new(
        permission_type: impl Into<String>,
        target: impl Into<String>,
        decision: impl Into<String>,
    ) -> Self {
        Self {
            permission_type: permission_type.into(),
            target: target.into(),
            decision: decision.into(),
            matched_rule: None,
            duration_ms: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.debug.title"),
                TextStyle::bold(),
            ),
            UiNode::row(vec![
                UiNode::styled_text(
                    catalog.t(locale, "tui.permission.debug.type"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(&self.permission_type, TextStyle::default()),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    catalog.t(locale, "tui.permission.debug.target"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(&self.target, TextStyle::default()),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    catalog.t(locale, "tui.permission.debug.decision"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(&self.decision, TextStyle::default()),
            ]),
        ];

        if let Some(ref rule) = self.matched_rule {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(
                    catalog.t(locale, "tui.permission.debug.rule"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(rule, TextStyle::default()),
            ]));
        }

        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.debug.time"),
                TextStyle::dim(),
            ),
            UiNode::styled_text(format!("{}ms", self.duration_ms), TextStyle::dim()),
        ]));

        UiNode::column(rows)
    }
}

/// Worker 标记。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerBadgeState {
    /// Worker 名称。
    pub worker_name: String,
    /// 是否活跃。
    pub active: bool,
    /// 待定权限数。
    pub pending_permissions: usize,
}

impl WorkerBadgeState {
    /// 创建。
    pub fn new(worker_name: impl Into<String>) -> Self {
        Self {
            worker_name: worker_name.into(),
            active: false,
            pending_permissions: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let status = if self.active {
            UiNode::styled_text("●", TextStyle::color(TuiColor::Success))
        } else {
            UiNode::styled_text("○", TextStyle::dim())
        };

        let mut parts = vec![
            status,
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(&self.worker_name, TextStyle::default()),
        ];

        if self.pending_permissions > 0 {
            let pending_count = self.pending_permissions.to_string();
            parts.push(UiNode::styled_text(
                format!(
                    " ({})",
                    catalog.t_with_params(
                        locale,
                        "tui.permission.worker.pending",
                        &[("count", pending_count.as_str())],
                    )
                ),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        UiNode::row(parts)
    }
}

/// 沙箱权限请求。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxPermissionRequest {
    /// 操作类型。
    pub operation: String,
    /// 目标路径。
    pub target: String,
    /// 是否在沙箱内。
    pub in_sandbox: bool,
    /// 是否需要确认。
    pub needs_confirmation: bool,
}

impl SandboxPermissionRequest {
    /// 创建。
    pub fn new(operation: impl Into<String>, target: impl Into<String>, in_sandbox: bool) -> Self {
        Self {
            operation: operation.into(),
            target: target.into(),
            in_sandbox,
            needs_confirmation: true,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let sandbox_status = if self.in_sandbox {
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.sandbox.sandboxed"),
                TextStyle::color(TuiColor::Success),
            )
        } else {
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.sandbox.unsandboxed"),
                TextStyle::color(TuiColor::Warning),
            )
        };

        UiNode::column(vec![
            UiNode::row(vec![
                UiNode::styled_text(
                    format!("{} ", catalog.t(locale, "tui.permission.request")),
                    TextStyle::bold(),
                ),
                sandbox_status,
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    catalog.t(locale, "tui.permission.operation"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(&self.operation, TextStyle::default()),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(catalog.t(locale, "tui.permission.target"), TextStyle::dim()),
                UiNode::styled_text(&self.target, TextStyle::default()),
            ]),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_explanation() {
        let exp = PermissionExplanation::new("bash", "Execute shell commands", RiskLevel::High);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&exp.render_for_locale(Locale::En));
        assert!(output.contains("bash"));
        assert!(output.contains("High Risk"));
    }

    #[test]
    fn permission_debug_info() {
        let info = PermissionDebugInfo::new("file_read", "/etc/passwd", "denied");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&info.render());
        assert!(output.contains("file_read"));
        assert!(output.contains("denied"));
    }

    #[test]
    fn worker_badge() {
        let mut badge = WorkerBadgeState::new("worker-1");
        badge.active = true;
        badge.pending_permissions = 2;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&badge.render_for_locale(Locale::En));
        assert!(output.contains("worker-1"));
        assert!(output.contains("pending"));
    }

    #[test]
    fn sandbox_permission() {
        let req = SandboxPermissionRequest::new("write", "/tmp/test.txt", true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&req.render_for_locale(Locale::En));
        assert!(output.contains("Sandboxed"));
        assert!(output.contains("write"));
    }

    #[test]
    fn risk_level_display() {
        assert_eq!(RiskLevel::Low.label(), "Low Risk");
        assert_eq!(RiskLevel::Critical.label(), "Critical");
    }
}
