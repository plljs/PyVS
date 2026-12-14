//! 引导向导。
//!
//! 提供首次使用的引导向导，包括 API 密钥设置、模型选择等步骤。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 引导步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    /// 欢迎页面。
    Welcome,
    /// API 密钥设置。
    ApiKey,
    /// 模型选择。
    ModelSelection,
    /// 权限设置。
    Permissions,
    /// 完成。
    Complete,
}

impl OnboardingStep {
    /// 使用指定语言返回步骤标题。
    pub fn title_for_locale(self, locale: Locale) -> String {
        let key = match self {
            OnboardingStep::Welcome => "tui.onboarding.step.welcome",
            OnboardingStep::ApiKey => "tui.onboarding.step.apiKey",
            OnboardingStep::ModelSelection => "tui.onboarding.step.model",
            OnboardingStep::Permissions => "tui.onboarding.step.permissions",
            OnboardingStep::Complete => "tui.onboarding.step.complete",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    /// 返回步骤标题。
    pub fn title(self) -> &'static str {
        match self {
            OnboardingStep::Welcome => "Welcome",
            OnboardingStep::ApiKey => "API Key Setup",
            OnboardingStep::ModelSelection => "Model Selection",
            OnboardingStep::Permissions => "Permissions",
            OnboardingStep::Complete => "Setup Complete",
        }
    }

    /// 返回步骤序号。
    pub fn index(self) -> usize {
        match self {
            OnboardingStep::Welcome => 0,
            OnboardingStep::ApiKey => 1,
            OnboardingStep::ModelSelection => 2,
            OnboardingStep::Permissions => 3,
            OnboardingStep::Complete => 4,
        }
    }

    /// 总步骤数。
    pub fn total() -> usize {
        5
    }

    /// 下一步。
    pub fn next(self) -> Option<Self> {
        match self {
            OnboardingStep::Welcome => Some(OnboardingStep::ApiKey),
            OnboardingStep::ApiKey => Some(OnboardingStep::ModelSelection),
            OnboardingStep::ModelSelection => Some(OnboardingStep::Permissions),
            OnboardingStep::Permissions => Some(OnboardingStep::Complete),
            OnboardingStep::Complete => None,
        }
    }

    /// 上一步。
    pub fn prev(self) -> Option<Self> {
        match self {
            OnboardingStep::Welcome => None,
            OnboardingStep::ApiKey => Some(OnboardingStep::Welcome),
            OnboardingStep::ModelSelection => Some(OnboardingStep::ApiKey),
            OnboardingStep::Permissions => Some(OnboardingStep::ModelSelection),
            OnboardingStep::Complete => Some(OnboardingStep::Permissions),
        }
    }
}

/// 权限模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    /// 自动批准所有。
    Auto,
    /// 每次询问。
    Ask,
    /// 仅批准安全操作。
    Safe,
}

impl PermissionMode {
    /// 使用指定语言返回权限模式名称。
    pub fn display_name_for_locale(self, locale: Locale) -> String {
        let key = match self {
            PermissionMode::Auto => "tui.onboarding.permission.auto",
            PermissionMode::Ask => "tui.onboarding.permission.ask",
            PermissionMode::Safe => "tui.onboarding.permission.safe",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    /// 使用指定语言返回权限模式描述。
    pub fn description_for_locale(self, locale: Locale) -> String {
        let key = match self {
            PermissionMode::Auto => "tui.onboarding.permission.autoDescription",
            PermissionMode::Ask => "tui.onboarding.permission.askDescription",
            PermissionMode::Safe => "tui.onboarding.permission.safeDescription",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    /// 返回显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            PermissionMode::Auto => "Auto (approve all)",
            PermissionMode::Ask => "Ask (confirm each)",
            PermissionMode::Safe => "Safe (auto-approve safe ops)",
        }
    }

    /// 返回描述。
    pub fn description(self) -> &'static str {
        match self {
            PermissionMode::Auto => "All tool calls are automatically approved",
            PermissionMode::Ask => "You'll be asked to approve each tool call",
            PermissionMode::Safe => {
                "Safe operations are auto-approved, risky ones need confirmation"
            }
        }
    }
}

/// 引导向导状态。
#[derive(Debug, Clone, PartialEq)]
pub struct OnboardingState {
    /// 当前步骤。
    pub step: OnboardingStep,
    /// API 密钥输入。
    pub api_key: String,
    /// API 密钥光标位置。
    pub api_key_cursor: usize,
    /// 选中的模型索引。
    pub selected_model: usize,
    /// 可用模型列表。
    pub models: Vec<String>,
    /// 选中的权限模式索引。
    pub selected_permission: usize,
    /// 可用权限模式。
    pub permissions: Vec<PermissionMode>,
    /// 是否已完成。
    pub done: bool,
    /// 是否已取消。
    pub cancelled: bool,
    /// 密钥验证状态。
    pub api_key_valid: Option<bool>,
    /// 密钥验证消息。
    pub api_key_message: Option<String>,
}

impl OnboardingState {
    /// 创建引导向导。
    pub fn new() -> Self {
        Self {
            step: OnboardingStep::Welcome,
            api_key: String::new(),
            api_key_cursor: 0,
            selected_model: 0,
            models: poem_utils::model_registry::global_registry()
                .list_by_provider("anthropic")
                .iter()
                .map(|m| m.id.clone())
                .collect(),
            selected_permission: 1, // 默认 Ask
            permissions: vec![
                PermissionMode::Auto,
                PermissionMode::Ask,
                PermissionMode::Safe,
            ],
            done: false,
            cancelled: false,
            api_key_valid: None,
            api_key_message: None,
        }
    }

    /// 设置可用模型。
    pub fn with_models(mut self, models: Vec<String>) -> Self {
        self.models = models;
        self
    }

    /// 进入下一步。
    pub fn next_step(&mut self) {
        if let Some(next) = self.step.next() {
            self.step = next;
            if next == OnboardingStep::Complete {
                self.done = true;
            }
        }
    }

    /// 返回上一步。
    pub fn prev_step(&mut self) {
        if let Some(prev) = self.step.prev() {
            self.step = prev;
        }
    }

    /// 输入 API 密钥字符。
    pub fn input_api_key_char(&mut self, ch: char) {
        self.api_key.insert(self.api_key_cursor, ch);
        self.api_key_cursor += 1;
        self.api_key_valid = None;
    }

    /// API 密钥退格。
    pub fn api_key_backspace(&mut self) {
        if self.api_key_cursor > 0 {
            let prev = self.api_key[..self.api_key_cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.api_key.replace_range(prev..self.api_key_cursor, "");
            self.api_key_cursor = prev;
            self.api_key_valid = None;
        }
    }

    /// 验证 API 密钥。
    pub fn validate_api_key(&mut self) {
        if self.api_key.starts_with("sk-") && self.api_key.len() > 10 {
            self.api_key_valid = Some(true);
            self.api_key_message = Some("API key format looks valid".to_string());
        } else {
            self.api_key_valid = Some(false);
            self.api_key_message =
                Some("API key should start with 'sk-' and be at least 10 characters".to_string());
        }
    }

    /// 选择模型。
    pub fn select_model(&mut self, index: usize) {
        if index < self.models.len() {
            self.selected_model = index;
        }
    }

    /// 模型向上选择。
    pub fn model_up(&mut self) {
        self.selected_model = self.selected_model.saturating_sub(1);
    }

    /// 模型向下选择。
    pub fn model_down(&mut self) {
        if self.selected_model + 1 < self.models.len() {
            self.selected_model += 1;
        }
    }

    /// 权限向上选择。
    pub fn permission_up(&mut self) {
        self.selected_permission = self.selected_permission.saturating_sub(1);
    }

    /// 权限向下选择。
    pub fn permission_down(&mut self) {
        if self.selected_permission + 1 < self.permissions.len() {
            self.selected_permission += 1;
        }
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if self.done || self.cancelled {
            return;
        }

        match self.step {
            OnboardingStep::Welcome => match event.code {
                crate::KeyCode::Enter => self.next_step(),
                crate::KeyCode::Escape => self.cancel(),
                _ => {}
            },
            OnboardingStep::ApiKey => match event.code {
                crate::KeyCode::Escape => self.prev_step(),
                crate::KeyCode::Enter => self.next_step(),
                crate::KeyCode::Backspace => self.api_key_backspace(),
                crate::KeyCode::Char(ch) => self.input_api_key_char(ch),
                crate::KeyCode::Tab => self.validate_api_key(),
                _ => {}
            },
            OnboardingStep::ModelSelection => match event.code {
                crate::KeyCode::Escape => self.prev_step(),
                crate::KeyCode::Enter => self.next_step(),
                crate::KeyCode::Up => self.model_up(),
                crate::KeyCode::Down => self.model_down(),
                _ => {}
            },
            OnboardingStep::Permissions => match event.code {
                crate::KeyCode::Escape => self.prev_step(),
                crate::KeyCode::Enter => self.next_step(),
                crate::KeyCode::Up => self.permission_up(),
                crate::KeyCode::Down => self.permission_down(),
                _ => {}
            },
            OnboardingStep::Complete => {
                // Complete 步骤不处理键盘事件
            }
        }
    }

    /// 渲染进度条。
    fn render_progress(&self) -> UiNode {
        let current = self.step.index();
        let total = OnboardingStep::total();
        let mut parts = Vec::new();

        for i in 0..total {
            if i < current {
                parts.push(UiNode::styled_text(
                    "●",
                    TextStyle::color(TuiColor::Success),
                ));
            } else if i == current {
                parts.push(UiNode::styled_text(
                    "◉",
                    TextStyle::color(TuiColor::Suggestion),
                ));
            } else {
                parts.push(UiNode::styled_text("○", TextStyle::dim()));
            }
            if i < total - 1 {
                parts.push(UiNode::styled_text("─", TextStyle::dim()));
            }
        }

        UiNode::row(parts)
    }

    /// 渲染引导向导。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 使用指定语言渲染引导向导。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        if self.cancelled {
            return UiNode::EmptyLine;
        }

        let mut rows = vec![
            // 进度条
            self.render_progress(),
            UiNode::EmptyLine,
            // 步骤标题
            UiNode::styled_text(self.step.title_for_locale(locale), TextStyle::bold()),
            UiNode::EmptyLine,
        ];

        match self.step {
            OnboardingStep::Welcome => {
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.welcomeTitle"),
                    TextStyle::color(TuiColor::Suggestion),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.welcomeDescription"),
                ));
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.welcomeConfigure"),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.continueHint"),
                    TextStyle::dim(),
                ));
            }
            OnboardingStep::ApiKey => {
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.apiKeyPrompt"),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::row(vec![
                    UiNode::text("  "),
                    UiNode::text(&self.api_key),
                    UiNode::styled_text("█", TextStyle::dim()),
                ]));
                rows.push(UiNode::EmptyLine);

                // 验证状态
                if let Some(msg) = &self.api_key_message {
                    let style = if self.api_key_valid == Some(true) {
                        TextStyle::color(TuiColor::Success)
                    } else {
                        TextStyle::color(TuiColor::Error)
                    };
                    rows.push(UiNode::styled_text(format!("  {}", msg), style));
                }

                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.apiKeyHint"),
                    TextStyle::dim(),
                ));
            }
            OnboardingStep::ModelSelection => {
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.modelPrompt"),
                ));
                rows.push(UiNode::EmptyLine);

                for (i, model) in self.models.iter().enumerate() {
                    let selected = i == self.selected_model;
                    let prefix = if selected { "> " } else { "  " };
                    let style = if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    };
                    rows.push(UiNode::row(vec![
                        UiNode::styled_text(prefix, style.clone()),
                        UiNode::styled_text(model, style),
                    ]));
                }

                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.navigationHint"),
                    TextStyle::dim(),
                ));
            }
            OnboardingStep::Permissions => {
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.permissionPrompt"),
                ));
                rows.push(UiNode::EmptyLine);

                for (i, perm) in self.permissions.iter().enumerate() {
                    let selected = i == self.selected_permission;
                    let prefix = if selected { "> " } else { "  " };
                    let style = if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    };
                    rows.push(UiNode::row(vec![
                        UiNode::styled_text(prefix, style.clone()),
                        UiNode::styled_text(perm.display_name_for_locale(locale), style),
                    ]));

                    if selected {
                        rows.push(UiNode::styled_text(
                            format!("    {}", perm.description_for_locale(locale)),
                            TextStyle::dim(),
                        ));
                    }
                }

                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.navigationHint"),
                    TextStyle::dim(),
                ));
            }
            OnboardingStep::Complete => {
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.completeTitle"),
                    TextStyle::color(TuiColor::Success),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::text(
                    catalog.t(locale, "tui.onboarding.configuration"),
                ));
                rows.push(UiNode::styled_text(
                    format!(
                        "  {}: {}",
                        catalog.t(locale, "tui.onboarding.modelLabel"),
                        self.models[self.selected_model]
                    ),
                    TextStyle::dim(),
                ));
                rows.push(UiNode::styled_text(
                    format!(
                        "  {}: {}",
                        catalog.t(locale, "tui.onboarding.permissionsLabel"),
                        self.permissions[self.selected_permission].display_name_for_locale(locale)
                    ),
                    TextStyle::dim(),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    catalog.t(locale, "tui.onboarding.startHint"),
                    TextStyle::color(TuiColor::Suggestion),
                ));
            }
        }

        UiNode::column(rows)
    }
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboarding_step_navigation() {
        assert_eq!(OnboardingStep::Welcome.next(), Some(OnboardingStep::ApiKey));
        assert_eq!(
            OnboardingStep::Complete.prev(),
            Some(OnboardingStep::Permissions)
        );
        assert!(OnboardingStep::Welcome.prev().is_none());
        assert!(OnboardingStep::Complete.next().is_none());
    }

    #[test]
    fn onboarding_step_index() {
        assert_eq!(OnboardingStep::Welcome.index(), 0);
        assert_eq!(OnboardingStep::Complete.index(), 4);
        assert_eq!(OnboardingStep::total(), 5);
    }

    #[test]
    fn permission_mode_display() {
        assert_eq!(PermissionMode::Auto.display_name(), "Auto (approve all)");
        assert!(!PermissionMode::Ask.description().is_empty());
    }

    #[test]
    fn onboarding_state_new() {
        let state = OnboardingState::new();
        assert_eq!(state.step, OnboardingStep::Welcome);
        assert!(!state.done);
        assert!(!state.cancelled);
    }

    #[test]
    fn onboarding_next_prev_step() {
        let mut state = OnboardingState::new();
        state.next_step();
        assert_eq!(state.step, OnboardingStep::ApiKey);
        state.prev_step();
        assert_eq!(state.step, OnboardingStep::Welcome);
    }

    #[test]
    fn onboarding_api_key_input() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::ApiKey;
        state.input_api_key_char('s');
        state.input_api_key_char('k');
        state.input_api_key_char('-');
        assert_eq!(state.api_key, "sk-");
        state.api_key_backspace();
        assert_eq!(state.api_key, "sk");
    }

    #[test]
    fn onboarding_validate_api_key() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::ApiKey;
        state.api_key = "sk-test12345".to_string();
        state.validate_api_key();
        assert_eq!(state.api_key_valid, Some(true));

        state.api_key = "bad".to_string();
        state.validate_api_key();
        assert_eq!(state.api_key_valid, Some(false));
    }

    #[test]
    fn onboarding_model_selection() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::ModelSelection;
        state.model_down();
        assert_eq!(state.selected_model, 1);
        state.model_up();
        assert_eq!(state.selected_model, 0);
    }

    #[test]
    fn onboarding_permission_selection() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::Permissions;
        state.permission_down();
        assert_eq!(state.selected_permission, 2);
        state.permission_up();
        assert_eq!(state.selected_permission, 1);
    }

    #[test]
    fn onboarding_complete() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::Permissions;
        state.next_step();
        assert_eq!(state.step, OnboardingStep::Complete);
        assert!(state.done);
    }

    #[test]
    fn onboarding_cancel() {
        let mut state = OnboardingState::new();
        state.cancel();
        assert!(state.cancelled);
    }

    #[test]
    fn onboarding_render_welcome() {
        let state = OnboardingState::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Welcome"));
        assert!(output.contains("PoemAI"));
    }

    #[test]
    fn onboarding_render_api_key() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::ApiKey;
        state.api_key = "sk-test".to_string();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("API key"));
    }

    #[test]
    fn onboarding_render_model_selection() {
        let mut state = OnboardingState::new();
        state.step = OnboardingStep::ModelSelection;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("model"));
        assert!(output.contains("poem-sonnet") || output.contains("Sonnet"));
    }
}
