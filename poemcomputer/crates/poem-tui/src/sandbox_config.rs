//! 沙箱配置组件。
//!
//! 提供沙箱配置、依赖、覆盖和违规视图。

use crate::{TextStyle, TuiColor, UiNode};

/// 沙箱配置状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxConfigState {
    /// 是否启用沙箱。
    pub enabled: bool,
    /// 允许的路径。
    pub allowed_paths: Vec<String>,
    /// 拒绝的路径。
    pub denied_paths: Vec<String>,
    /// 绕过沙箱的命令模式。
    pub excluded_commands: Vec<String>,
    /// 当前可执行该策略的后端。
    pub backend: Option<String>,
    /// 设置是否被更高优先级配置锁定。
    pub settings_locked: bool,
    /// 当前选中标签（0=基本，1=路径，2=命令）。
    pub tab: usize,
    /// 是否打开。
    pub open: bool,
}

impl SandboxConfigState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            enabled: true,
            allowed_paths: Vec::new(),
            denied_paths: Vec::new(),
            excluded_commands: Vec::new(),
            backend: None,
            settings_locked: false,
            tab: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.b618b693a2ed"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        // 标签
        let tabs = [
            poem_i18n::t("tui.label.0e35f6e9742e"),
            poem_i18n::t("tui.label.9c7995b5bc81"),
            poem_i18n::t("tui.help.section.commands"),
        ];
        let tab_row: Vec<UiNode> = tabs
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let style = if i == self.tab {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::dim()
                };
                UiNode::styled_text(format!("[{name}] "), style)
            })
            .collect();
        rows.push(UiNode::row(tab_row));
        rows.push(UiNode::EmptyLine);

        match self.tab {
            0 => {
                let status = if self.enabled {
                    poem_i18n::t("plugins.store.status.enabled")
                } else {
                    poem_i18n::t("ui.text.f95ea7f4c063")
                };
                let color = if self.enabled {
                    TuiColor::Success
                } else {
                    TuiColor::Error
                };
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(
                        poem_i18n::t("tui.permission.detail.mcp.status"),
                        TextStyle::dim(),
                    ),
                    UiNode::styled_text(status, TextStyle::color(color)),
                ]));
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(poem_i18n::t("tui.text.19abbd56a34b"), TextStyle::dim()),
                    UiNode::text(
                        self.backend
                            .clone()
                            .unwrap_or_else(|| poem_i18n::t("tui.label.ca1844969742")),
                    ),
                ]));
                if self.settings_locked {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.text.7dfff80b55f4"),
                        TextStyle::color(TuiColor::Warning),
                    ));
                }
            }
            1 => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.text.4b171d226aef"),
                    TextStyle::bold(),
                ));
                if self.allowed_paths.is_empty() {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.text.889a81e12388"),
                        TextStyle::dim(),
                    ));
                } else {
                    for path in &self.allowed_paths {
                        rows.push(UiNode::styled_text(
                            format!("  ✓ {path}"),
                            TextStyle::color(TuiColor::Success),
                        ));
                    }
                }
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.text.7e6ac24264fd"),
                    TextStyle::bold(),
                ));
                if self.denied_paths.is_empty() {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.text.889a81e12388"),
                        TextStyle::dim(),
                    ));
                } else {
                    for path in &self.denied_paths {
                        rows.push(UiNode::styled_text(
                            format!("  ✗ {path}"),
                            TextStyle::color(TuiColor::Error),
                        ));
                    }
                }
            }
            2 => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.text.a901e72cd7ab"),
                    TextStyle::bold(),
                ));
                if self.excluded_commands.is_empty() {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.text.889a81e12388"),
                        TextStyle::dim(),
                    ));
                } else {
                    for cmd in &self.excluded_commands {
                        rows.push(UiNode::styled_text(
                            format!("  $ {cmd}"),
                            TextStyle::default(),
                        ));
                    }
                }
            }
            _ => {}
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            if self.tab == 0 && !self.settings_locked {
                poem_i18n::t("tui.sandbox.toggleHint")
            } else {
                poem_i18n::t("tui.label.ebf6b9ece1c5")
            },
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

impl Default for SandboxConfigState {
    fn default() -> Self {
        Self::new()
    }
}

/// 沙箱依赖状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxDependenciesState {
    /// 依赖列表。
    pub dependencies: Vec<SandboxDependency>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

/// 沙箱依赖。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxDependency {
    /// 名称。
    pub name: String,
    /// 版本。
    pub version: String,
    /// 是否已安装。
    pub installed: bool,
    /// 来源。
    pub source: String,
}

impl SandboxDependency {
    /// 创建。
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            installed: false,
            source: source.into(),
        }
    }
}

impl SandboxDependenciesState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            dependencies: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.396537788c95"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.dependencies.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.5ad32adb29d2"),
                TextStyle::dim(),
            ));
        } else {
            for (i, dep) in self.dependencies.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let status = if dep.installed { "✓" } else { "○" };
                let status_color = if dep.installed {
                    TuiColor::Success
                } else {
                    TuiColor::Dim
                };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(status, TextStyle::color(status_color)),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&dep.name, style),
                    UiNode::styled_text(
                        format!(" {} ({})", dep.version, dep.source),
                        TextStyle::dim(),
                    ),
                ]));
            }
        }

        UiNode::column(rows)
    }
}

impl Default for SandboxDependenciesState {
    fn default() -> Self {
        Self::new()
    }
}

/// 沙箱覆盖状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxOverridesState {
    /// 覆盖规则。
    pub overrides: Vec<SandboxOverride>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

/// 沙箱覆盖规则。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxOverride {
    /// 操作类型。
    pub operation: String,
    /// 目标。
    pub target: String,
    /// 覆盖行为（allow/deny/ask）。
    pub behavior: String,
    /// 是否启用。
    pub enabled: bool,
}

impl SandboxOverride {
    /// 创建。
    pub fn new(
        operation: impl Into<String>,
        target: impl Into<String>,
        behavior: impl Into<String>,
    ) -> Self {
        Self {
            operation: operation.into(),
            target: target.into(),
            behavior: behavior.into(),
            enabled: true,
        }
    }
}

impl SandboxOverridesState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            overrides: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.a4e867a06f95"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.overrides.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.ba709291527e"),
                TextStyle::dim(),
            ));
        } else {
            for (i, ovr) in self.overrides.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let status = if ovr.enabled { "●" } else { "○" };
                let status_color = if ovr.enabled {
                    TuiColor::Success
                } else {
                    TuiColor::Dim
                };
                let behavior_color = match ovr.behavior.as_str() {
                    "allow" => TuiColor::Success,
                    "deny" => TuiColor::Error,
                    _ => TuiColor::Warning,
                };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(status, TextStyle::color(status_color)),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&ovr.operation, style.clone()),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&ovr.target, style),
                    UiNode::styled_text(" → ", TextStyle::dim()),
                    UiNode::styled_text(&ovr.behavior, TextStyle::color(behavior_color)),
                ]));
            }
        }

        UiNode::column(rows)
    }
}

impl Default for SandboxOverridesState {
    fn default() -> Self {
        Self::new()
    }
}

/// 沙箱违规视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxViolationState {
    /// 违规列表。
    pub violations: Vec<SandboxViolation>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
    /// 是否展开详情。
    pub expanded: bool,
}

/// 沙箱违规。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxViolation {
    /// 操作类型。
    pub operation: String,
    /// 目标路径。
    pub target: String,
    /// 时间。
    pub timestamp: String,
    /// 是否被阻止。
    pub blocked: bool,
    /// 详情。
    pub details: Option<String>,
}

impl SandboxViolation {
    /// 创建。
    pub fn new(
        operation: impl Into<String>,
        target: impl Into<String>,
        timestamp: impl Into<String>,
        blocked: bool,
    ) -> Self {
        Self {
            operation: operation.into(),
            target: target.into(),
            timestamp: timestamp.into(),
            blocked,
            details: None,
        }
    }
}

impl SandboxViolationState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            violations: Vec::new(),
            cursor: 0,
            open: false,
            expanded: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.e5da79526c85"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.violations.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.b6e6cb6432da"),
                TextStyle::dim(),
            ));
        } else {
            for (i, violation) in self.violations.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let icon = if violation.blocked { "✗" } else { "⚠" };
                let icon_color = if violation.blocked {
                    TuiColor::Error
                } else {
                    TuiColor::Warning
                };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(icon, TextStyle::color(icon_color)),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&violation.operation, style.clone()),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&violation.target, style),
                    UiNode::styled_text(format!(" ({})", violation.timestamp), TextStyle::dim()),
                ]));

                if self.expanded
                    && let Some(ref details) = violation.details
                {
                    rows.push(UiNode::styled_text(
                        format!("    {details}"),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        UiNode::column(rows)
    }
}

impl Default for SandboxViolationState {
    fn default() -> Self {
        Self::new()
    }
}

/// 沙箱提示页脚提示。
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxPromptFooterHint {
    /// 是否在沙箱内。
    pub in_sandbox: bool,
    /// 沙箱名称。
    pub sandbox_name: Option<String>,
}

impl SandboxPromptFooterHint {
    /// 创建。
    pub fn new(in_sandbox: bool) -> Self {
        Self {
            in_sandbox,
            sandbox_name: None,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.in_sandbox {
            return UiNode::EmptyLine;
        }

        let name = self.sandbox_name.as_deref().unwrap_or("sandbox");
        UiNode::styled_text(format!("[{name}]"), TextStyle::color(TuiColor::Success))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_config() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SandboxConfigState::new();
        state.open = true;
        state.allowed_paths.push("/tmp".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Sandbox Configuration"));
    }

    #[test]
    fn sandbox_dependencies() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SandboxDependenciesState::new();
        state
            .dependencies
            .push(SandboxDependency::new("node", "18.0", "npm"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("node"));
    }

    #[test]
    fn sandbox_overrides() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SandboxOverridesState::new();
        state
            .overrides
            .push(SandboxOverride::new("write", "/tmp/*", "allow"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("write"));
        assert!(output.contains("allow"));
    }

    #[test]
    fn sandbox_violations() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SandboxViolationState::new();
        state.violations.push(SandboxViolation::new(
            "read",
            "/etc/passwd",
            "10:30:00",
            true,
        ));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("/etc/passwd"));
    }

    #[test]
    fn sandbox_prompt_footer() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut hint = SandboxPromptFooterHint::new(true);
        hint.sandbox_name = Some("test-box".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&hint.render());
        assert!(output.contains("test-box"));
    }
}
