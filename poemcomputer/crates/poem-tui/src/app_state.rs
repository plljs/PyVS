//! 统一应用状态管理。
//!
//! 对齐 TypeScript 的 AppState/AppStateStore，提供全局状态管理。

use crate::{TextStyle, TuiColor, UiNode};

/// 应用阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPhase {
    /// 启动中。
    Starting,
    /// Logo 动画。
    Logo,
    /// 初始化。
    Initializing,
    /// REPL 交互。
    Repl,
    /// 思考中（等待 API 响应）。
    Thinking,
    /// 工具调用中。
    ToolRunning,
    /// 显示结果。
    Result,
    /// 退出确认。
    ExitConfirm,
    /// 已退出。
    Exited,
}

impl AppPhase {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            AppPhase::Starting => "Starting",
            AppPhase::Logo => "Logo",
            AppPhase::Initializing => "Initializing",
            AppPhase::Repl => "REPL",
            AppPhase::Thinking => "Thinking",
            AppPhase::ToolRunning => "Tool Running",
            AppPhase::Result => "Result",
            AppPhase::ExitConfirm => "Exit Confirm",
            AppPhase::Exited => "Exited",
        }
    }
}

/// 权限模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    /// 正常模式（每次询问）。
    Normal,
    /// 自动模式（自动允许安全操作）。
    Auto,
    /// 信任模式（信任项目内所有操作）。
    Trust,
    /// YOLO 模式（允许一切）。
    Yolo,
}

impl PermissionMode {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            PermissionMode::Normal => "Normal",
            PermissionMode::Auto => "Auto",
            PermissionMode::Trust => "Trust",
            PermissionMode::Yolo => "YOLO",
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            PermissionMode::Normal => "🔒",
            PermissionMode::Auto => "⚡",
            PermissionMode::Trust => "🛡",
            PermissionMode::Yolo => "🔓",
        }
    }
}

/// 模型信息。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    /// 模型 ID。
    pub id: String,
    /// 显示名称。
    pub display_name: String,
    /// 是否可用。
    pub available: bool,
}

impl ModelInfo {
    /// 创建。
    pub fn new(id: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            available: true,
        }
    }
}

/// 会话信息。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionInfo {
    /// 会话 ID。
    pub id: String,
    /// 会话名称。
    pub name: String,
    /// 项目路径。
    pub project_path: String,
    /// 创建时间。
    pub created_at: String,
    /// 消息数。
    pub message_count: usize,
}

/// 应用状态。
///
/// 对齐 TypeScript 的 AppState，包含所有全局状态。
#[derive(Debug, Clone)]
pub struct AppState {
    /// 当前阶段。
    pub phase: AppPhase,
    /// 当前模型。
    pub current_model: ModelInfo,
    /// 权限模式。
    pub permission_mode: PermissionMode,
    /// 是否忙碌。
    pub busy: bool,
    /// 当前会话。
    pub session: Option<SessionInfo>,
    /// 工作目录。
    pub cwd: String,
    /// 是否在沙箱中。
    pub in_sandbox: bool,
    /// 快速模式是否启用。
    pub fast_mode: bool,
    /// 思考预算。
    pub thinking_budget: Option<usize>,
    /// 令牌使用量。
    pub token_usage: TokenUsage,
    /// 错误消息。
    pub error: Option<String>,
    /// 警告消息。
    pub warning: Option<String>,
}

/// 令牌使用量。
#[derive(Debug, Clone, Default)]
pub struct TokenUsage {
    /// 输入令牌。
    pub input_tokens: usize,
    /// 输出令牌。
    pub output_tokens: usize,
    /// 缓存令牌。
    pub cached_tokens: usize,
    /// 总成本（美元）。
    pub total_cost: f64,
}

impl TokenUsage {
    /// 总令牌数。
    pub fn total(&self) -> usize {
        self.input_tokens + self.output_tokens
    }

    /// 格式化成本。
    pub fn format_cost(&self) -> String {
        if self.total_cost < 0.01 {
            format!("${:.4}", self.total_cost)
        } else {
            format!("${:.2}", self.total_cost)
        }
    }

    /// 格式化令牌数。
    pub fn format_tokens(&self) -> String {
        if self.total() >= 1_000_000 {
            format!("{:.1}M", self.total() as f64 / 1_000_000.0)
        } else if self.total() >= 1000 {
            format!("{:.1}K", self.total() as f64 / 1000.0)
        } else {
            format!("{}", self.total())
        }
    }
}

impl AppState {
    /// 创建默认状态。
    pub fn new() -> Self {
        Self {
            phase: AppPhase::Starting,
            current_model: ModelInfo::new(
                poem_utils::model_registry::default_model_id(),
                poem_utils::model_registry::model_name_or_id(
                    poem_utils::model_registry::default_model_id(),
                ),
            ),
            permission_mode: PermissionMode::Normal,
            busy: false,
            session: None,
            cwd: String::new(),
            in_sandbox: false,
            fast_mode: false,
            thinking_budget: None,
            token_usage: TokenUsage::default(),
            error: None,
            warning: None,
        }
    }

    /// 是否可以接受输入。
    pub fn can_accept_input(&self) -> bool {
        matches!(self.phase, AppPhase::Repl) && !self.busy
    }

    /// 渲染状态栏。
    pub fn render_status_bar(&self) -> UiNode {
        let mut parts = Vec::new();

        // 模型
        parts.push(UiNode::styled_text(
            &self.current_model.display_name,
            TextStyle::default(),
        ));

        // 权限模式
        parts.push(UiNode::styled_text(
            format!(
                " {} {}",
                self.permission_mode.icon(),
                poem_i18n::t_label(self.permission_mode.label())
            ),
            TextStyle::dim(),
        ));

        // 快速模式
        if self.fast_mode {
            parts.push(UiNode::styled_text(
                poem_i18n::t("tui.text.a18025b8bfed"),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 令牌使用
        if self.token_usage.total() > 0 {
            parts.push(UiNode::styled_text(
                format!(" {}", self.token_usage.format_tokens()),
                TextStyle::dim(),
            ));
            parts.push(UiNode::styled_text(
                format!(" {}", self.token_usage.format_cost()),
                TextStyle::dim(),
            ));
        }

        // 沙箱
        if self.in_sandbox {
            parts.push(UiNode::styled_text(
                poem_i18n::t("tui.text.a5e19a3e8109"),
                TextStyle::color(TuiColor::Success),
            ));
        }

        // 忙碌状态
        if self.busy {
            parts.push(UiNode::styled_text(
                " ⟳",
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 错误
        if let Some(ref err) = self.error {
            parts.push(UiNode::styled_text(
                format!(" ✗ {err}"),
                TextStyle::color(TuiColor::Error),
            ));
        }

        UiNode::row(parts)
    }

    /// 渲染阶段指示器。
    pub fn render_phase_indicator(&self) -> UiNode {
        let (icon, color) = match self.phase {
            AppPhase::Starting => ("⟳", TuiColor::Suggestion),
            AppPhase::Logo => ("●", TuiColor::Suggestion),
            AppPhase::Initializing => ("⟳", TuiColor::Suggestion),
            AppPhase::Repl => ("●", TuiColor::Success),
            AppPhase::Thinking => ("💭", TuiColor::AnsiCyan),
            AppPhase::ToolRunning => ("⟳", TuiColor::Suggestion),
            AppPhase::Result => ("✓", TuiColor::Success),
            AppPhase::ExitConfirm => ("⚠", TuiColor::Warning),
            AppPhase::Exited => ("○", TuiColor::Dim),
        };

        UiNode::styled_text(
            format!("{icon} {}", poem_i18n::t_label(self.phase.label())),
            TextStyle::color(color),
        )
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 状态变更监听器。
pub trait StateListener {
    /// 状态变更回调。
    fn on_state_change(&self, state: &AppState);
}

/// 状态管理器。
pub struct StateManager {
    /// 当前状态。
    pub state: AppState,
    /// 监听器。
    listeners: Vec<Box<dyn StateListener>>,
}

impl StateManager {
    /// 创建。
    pub fn new() -> Self {
        Self {
            state: AppState::new(),
            listeners: Vec::new(),
        }
    }

    /// 添加监听器。
    pub fn add_listener(&mut self, listener: Box<dyn StateListener>) {
        self.listeners.push(listener);
    }

    /// 更新状态并通知监听器。
    pub fn update(&mut self, updater: impl FnOnce(&mut AppState)) {
        updater(&mut self.state);
        for listener in &self.listeners {
            listener.on_state_change(&self.state);
        }
    }

    /// 切换阶段。
    pub fn set_phase(&mut self, phase: AppPhase) {
        self.update(|state| {
            state.phase = phase;
        });
    }

    /// 设置忙碌状态。
    pub fn set_busy(&mut self, busy: bool) {
        self.update(|state| {
            state.busy = busy;
        });
    }

    /// 设置错误。
    pub fn set_error(&mut self, error: Option<String>) {
        self.update(|state| {
            state.error = error;
        });
    }

    /// 更新令牌使用量。
    pub fn update_tokens(&mut self, input: usize, output: usize, cost: f64) {
        self.update(|state| {
            state.token_usage.input_tokens += input;
            state.token_usage.output_tokens += output;
            state.token_usage.total_cost += cost;
        });
    }
}

impl Default for StateManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 状态选择器。
pub mod selectors {
    use super::*;

    /// 获取当前模型名称。
    pub fn current_model_name(state: &AppState) -> &str {
        &state.current_model.display_name
    }

    /// 是否正在思考。
    pub fn is_thinking(state: &AppState) -> bool {
        state.phase == AppPhase::Thinking
    }

    /// 是否正在运行工具。
    pub fn is_tool_running(state: &AppState) -> bool {
        state.phase == AppPhase::ToolRunning
    }

    /// 是否可以接受输入。
    pub fn can_accept_input(state: &AppState) -> bool {
        state.can_accept_input()
    }

    /// 获取总令牌数。
    pub fn total_tokens(state: &AppState) -> usize {
        state.token_usage.total()
    }

    /// 获取格式化成本。
    pub fn formatted_cost(state: &AppState) -> String {
        state.token_usage.format_cost()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_state_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = AppState::new();
        assert_eq!(state.phase, AppPhase::Starting);
        assert!(!state.busy);
    }

    #[test]
    fn app_phase_labels() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AppPhase::Repl.label(), "REPL");
        assert_eq!(AppPhase::Thinking.label(), "Thinking");
    }

    #[test]
    fn permission_mode() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(PermissionMode::Normal.label(), "Normal");
        assert_eq!(PermissionMode::Yolo.icon(), "🔓");
    }

    #[test]
    fn token_usage_format() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let usage = TokenUsage {
            input_tokens: 1500,
            output_tokens: 500,
            ..Default::default()
        };
        assert_eq!(usage.total(), 2000);
        assert_eq!(usage.format_tokens(), "2.0K");
    }

    #[test]
    fn token_usage_format_cost() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let usage = TokenUsage {
            total_cost: 0.005,
            ..Default::default()
        };
        assert_eq!(usage.format_cost(), "$0.0050");
        let usage2 = TokenUsage {
            total_cost: 1.5,
            ..Default::default()
        };
        assert_eq!(usage2.format_cost(), "$1.50");
    }

    #[test]
    fn state_manager() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = StateManager::new();
        manager.set_phase(AppPhase::Repl);
        assert_eq!(manager.state.phase, AppPhase::Repl);
        manager.set_busy(true);
        assert!(manager.state.busy);
    }

    #[test]
    fn state_manager_tokens() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = StateManager::new();
        manager.update_tokens(1000, 500, 0.01);
        assert_eq!(manager.state.token_usage.input_tokens, 1000);
        assert_eq!(manager.state.token_usage.output_tokens, 500);
    }

    #[test]
    fn selectors() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = AppState::new();
        state.phase = AppPhase::Thinking;
        assert!(selectors::is_thinking(&state));
        assert!(!selectors::can_accept_input(&state));
    }

    #[test]
    fn model_info() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let model = ModelInfo::new("claude-opus", "Claude Opus");
        assert_eq!(model.id, "claude-opus");
        assert!(model.available);
    }

    #[test]
    fn render_status_bar() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = AppState::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_status_bar());
        assert!(output.contains("Claude Sonnet"));
    }
}
