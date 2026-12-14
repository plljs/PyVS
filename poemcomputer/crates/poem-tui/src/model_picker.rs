//! 模型选择器。
//!
//! 提供模型切换 UI，支持努力级别、快速模式等功能。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 模型选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    /// 模型 ID。
    pub value: String,
    /// 显示标签。
    pub label: String,
    /// 描述。
    pub description: Option<String>,
    /// 是否支持努力级别。
    pub supports_effort: bool,
    /// 是否支持最大努力。
    pub supports_max_effort: bool,
    /// 是否为快速模式模型。
    pub is_fast_mode: bool,
    /// 是否为当前但不在默认模型列表中的模型。
    pub is_current_unknown: bool,
    /// 是否表示跟随默认模型的“无偏好”选项。
    pub is_no_preference: bool,
}

impl ModelOption {
    /// 创建模型选项。
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            description: None,
            supports_effort: false,
            supports_max_effort: false,
            is_fast_mode: false,
            is_current_unknown: false,
            is_no_preference: false,
        }
    }

    /// 创建跟随默认模型的选项。
    pub fn no_preference(label: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            value: NO_PREFERENCE_VALUE.to_string(),
            label: label.into(),
            description: Some(description.into()),
            supports_effort: false,
            supports_max_effort: false,
            is_fast_mode: false,
            is_current_unknown: false,
            is_no_preference: true,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 标记支持努力级别。
    pub fn with_effort(mut self) -> Self {
        self.supports_effort = true;
        self
    }

    /// 标记支持最大努力。
    pub fn with_max_effort(mut self) -> Self {
        self.supports_effort = true;
        self.supports_max_effort = true;
        self
    }

    /// 标记为快速模式模型。
    pub fn as_fast_mode(mut self) -> Self {
        self.is_fast_mode = true;
        self
    }

    /// 标记为当前但不在默认模型列表中的模型。
    pub fn as_current_unknown(mut self) -> Self {
        self.is_current_unknown = true;
        self.description
            .get_or_insert_with(|| "Current model".to_string());
        self
    }
}

/// 努力级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortLevel {
    /// 低努力（快速、简短）。
    Low,
    /// 中等努力。
    Medium,
    /// 高努力。
    High,
    /// 最大努力（最详细）。
    Max,
}

impl EffortLevel {
    /// 返回显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            EffortLevel::Low => "low",
            EffortLevel::Medium => "medium",
            EffortLevel::High => "high",
            EffortLevel::Max => "max",
        }
    }

    /// 返回符号。
    pub fn symbol(self) -> &'static str {
        match self {
            EffortLevel::Low => "▽",
            EffortLevel::Medium => "◇",
            EffortLevel::High => "△",
            EffortLevel::Max => "★",
        }
    }

    /// 从字符串解析。
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "low" => Some(EffortLevel::Low),
            "medium" => Some(EffortLevel::Medium),
            "high" => Some(EffortLevel::High),
            "max" => Some(EffortLevel::Max),
            _ => None,
        }
    }

    /// 下一个级别。
    pub fn next(self) -> Self {
        match self {
            EffortLevel::Low => EffortLevel::Medium,
            EffortLevel::Medium => EffortLevel::High,
            EffortLevel::High => EffortLevel::Max,
            EffortLevel::Max => EffortLevel::Low,
        }
    }

    /// 上一个级别。
    pub fn prev(self) -> Self {
        match self {
            EffortLevel::Low => EffortLevel::Max,
            EffortLevel::Medium => EffortLevel::Low,
            EffortLevel::High => EffortLevel::Medium,
            EffortLevel::Max => EffortLevel::High,
        }
    }
}

/// 模型选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPickerState {
    /// 可用模型列表。
    pub models: Vec<ModelOption>,
    /// 当前选中索引。
    pub selected: usize,
    /// 初始模型值。
    pub initial_value: Option<String>,
    /// 当前努力级别。
    pub effort: Option<EffortLevel>,
    /// 是否启用快速模式。
    pub fast_mode: bool,
    /// 是否显示快速模式提示。
    pub show_fast_mode_notice: bool,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已完成。
    pub done: bool,
    /// 已选择的模型值。
    pub selected_value: Option<String>,
    /// 是否已选择跟随默认模型。
    pub selected_no_preference: bool,
    /// 已选择的努力级别。
    pub selected_effort: Option<EffortLevel>,
    /// 是否显示努力级别切换。
    pub show_effort: bool,
    /// 是否已由用户显式切换努力级别。
    pub effort_toggled: bool,
}

impl ModelPickerState {
    /// 创建模型选择器。
    pub fn new(models: Vec<ModelOption>) -> Self {
        Self {
            models,
            selected: 0,
            initial_value: None,
            effort: None,
            fast_mode: false,
            show_fast_mode_notice: false,
            cancelled: false,
            done: false,
            selected_value: None,
            selected_no_preference: false,
            selected_effort: None,
            show_effort: false,
            effort_toggled: false,
        }
    }

    /// 在列表前添加跟随默认模型的选项。
    pub fn with_no_preference(
        mut self,
        label: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        self.models
            .insert(0, ModelOption::no_preference(label, description));
        self.selected = self
            .initial_value
            .as_ref()
            .and_then(|value| self.models.iter().position(|m| &m.value == value))
            .unwrap_or(0);
        self
    }

    /// 设置初始焦点为跟随默认模型。
    pub fn with_initial_no_preference(mut self) -> Self {
        if let Some(idx) = self.models.iter().position(|m| m.is_no_preference) {
            self.selected = idx;
        } else {
            self.models.insert(
                0,
                ModelOption::no_preference(
                    "Default (recommended)",
                    "Use the default model for this account",
                ),
            );
            self.selected = 0;
        }
        self.initial_value = None;
        self
    }

    /// 设置初始模型。
    pub fn with_initial(mut self, value: impl Into<String>) -> Self {
        let value = value.into();
        // 找到初始模型的索引
        if let Some(idx) = self.models.iter().position(|m| m.value == value) {
            self.selected = idx;
        } else {
            self.models.push(
                ModelOption::new(value.clone(), model_label_from_value(&value))
                    .as_current_unknown(),
            );
            self.selected = self.models.len().saturating_sub(1);
        }
        self.initial_value = Some(value);
        self
    }

    /// 设置努力级别。
    pub fn with_effort(mut self, effort: EffortLevel) -> Self {
        self.effort = Some(effort);
        self
    }

    /// 启用快速模式。
    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }

    /// 当前模型。
    pub fn current_model(&self) -> Option<&ModelOption> {
        self.models.get(self.selected)
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.sync_effort_for_focused_model();
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.models.len() {
            self.selected += 1;
        }
        self.sync_effort_for_focused_model();
    }

    /// 切换努力级别。
    pub fn cycle_effort(&mut self) {
        self.cycle_effort_direction(EffortCycleDirection::Next);
    }

    /// 按方向切换努力级别。
    pub fn cycle_effort_direction(&mut self, direction: EffortCycleDirection) {
        let Some(model) = self.current_model() else {
            return;
        };
        if !model.supports_effort {
            return;
        }
        let supports_max = model.supports_max_effort;
        let current = self
            .effort
            .unwrap_or_else(|| default_effort_for_model(model));
        let next = match direction {
            EffortCycleDirection::Next => next_supported_effort(current, supports_max),
            EffortCycleDirection::Previous => prev_supported_effort(current, supports_max),
        };
        self.effort = Some(next);
        self.effort_toggled = true;
    }

    /// 切换快速模式。
    pub fn toggle_fast_mode(&mut self) {
        self.fast_mode = !self.fast_mode;
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        if let Some(model) = self.models.get(self.selected) {
            self.selected_no_preference = model.is_no_preference;
            self.selected_value = if model.is_no_preference {
                None
            } else {
                Some(model.value.clone())
            };
            self.selected_effort = if self.effort_toggled && model.supports_effort {
                Some(clamp_effort_for_model(
                    self.effort
                        .unwrap_or_else(|| default_effort_for_model(model)),
                    model,
                ))
            } else {
                None
            };
            self.done = true;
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
        match event.code {
            crate::KeyCode::Escape => self.cancel(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Tab => self.cycle_effort(),
            crate::KeyCode::Right => self.cycle_effort_direction(EffortCycleDirection::Next),
            crate::KeyCode::Left => self.cycle_effort_direction(EffortCycleDirection::Previous),
            crate::KeyCode::Char('f') => self.toggle_fast_mode(),
            _ => {}
        }
    }

    fn sync_effort_for_focused_model(&mut self) {
        if self.effort_toggled {
            return;
        }
        if let Some(model) = self.current_model() {
            self.effort = if model.supports_effort {
                Some(default_effort_for_model(model))
            } else {
                None
            };
        }
    }

    /// 渲染模型选择器。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 使用指定语言渲染模型选择器。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        if self.cancelled {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.model.selectTitle"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.done {
            if let Some(model_label) = self.selected_model_label() {
                rows.push(UiNode::styled_text(
                    format!(
                        "{}: {}",
                        catalog.t(locale, "tui.model.selected"),
                        model_label
                    ),
                    TextStyle::color(TuiColor::Success),
                ));
                if let Some(effort) = self.selected_effort {
                    rows.push(UiNode::styled_text(
                        format!(
                            "  {}: {} {}",
                            catalog.t(locale, "tui.model.effort"),
                            effort.symbol(),
                            effort.display_name()
                        ),
                        TextStyle::dim(),
                    ));
                }
            }
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.model.closeHint"),
                TextStyle::dim(),
            ));
            return UiNode::column(rows);
        }

        // 快速模式状态
        if self.show_fast_mode_notice {
            let mode_text = if self.fast_mode {
                catalog.t(locale, "tui.model.fastOn")
            } else {
                catalog.t(locale, "tui.model.fastOff")
            };
            let style = if self.fast_mode {
                TextStyle::color(TuiColor::Success)
            } else {
                TextStyle::dim()
            };
            rows.push(UiNode::styled_text(
                format!(
                    "{} {}",
                    mode_text,
                    catalog.t(locale, "tui.model.fastToggleHint")
                ),
                style,
            ));
            rows.push(UiNode::EmptyLine);
        }

        // 模型列表
        for (i, model) in self.models.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            let mut parts = vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&model.label, style),
            ];

            // 标记
            if model.is_fast_mode {
                parts.push(UiNode::styled_text(
                    " ⚡",
                    TextStyle::color(TuiColor::Warning),
                ));
            }

            // 初始模型标记
            if self
                .initial_value
                .as_ref()
                .map(|v| v == &model.value)
                .unwrap_or(false)
            {
                parts.push(UiNode::styled_text(
                    format!(" ({})", catalog.t(locale, "tui.model.current")),
                    TextStyle::dim(),
                ));
            }

            rows.push(UiNode::row(parts));

            // 选中时显示描述
            if selected {
                if let Some(desc) = &model.description {
                    rows.push(UiNode::styled_text(
                        format!("    {}", desc),
                        TextStyle::dim(),
                    ));
                }

                // 努力级别
                if model.supports_effort {
                    let effort = self.effort.unwrap_or(EffortLevel::Medium);
                    rows.push(UiNode::styled_text(
                        format!(
                            "    {}: {} {} ({})",
                            catalog.t(locale, "tui.model.effort"),
                            effort.symbol(),
                            effort.display_name(),
                            catalog.t(locale, "tui.model.effortCycleHint")
                        ),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.model.navigationHint"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }

    fn selected_model_label(&self) -> Option<&str> {
        if self.selected_no_preference {
            return self
                .models
                .iter()
                .find(|m| m.is_no_preference)
                .map(|m| m.label.as_str());
        }
        let value = self.selected_value.as_ref()?;
        Some(
            self.models
                .iter()
                .find(|m| &m.value == value)
                .map(|m| m.label.as_str())
                .unwrap_or(value),
        )
    }
}

const NO_PREFERENCE_VALUE: &str = "__NO_PREFERENCE__";

/// 努力级别循环方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortCycleDirection {
    /// 下一个级别。
    Next,
    /// 上一个级别。
    Previous,
}

fn default_effort_for_model(model: &ModelOption) -> EffortLevel {
    if model.supports_max_effort {
        EffortLevel::High
    } else {
        EffortLevel::Medium
    }
}

fn next_supported_effort(current: EffortLevel, supports_max: bool) -> EffortLevel {
    let mut next = current.next();
    if !supports_max && next == EffortLevel::Max {
        next = EffortLevel::Low;
    }
    next
}

fn prev_supported_effort(current: EffortLevel, supports_max: bool) -> EffortLevel {
    let mut prev = current.prev();
    if !supports_max && prev == EffortLevel::Max {
        prev = EffortLevel::High;
    }
    prev
}

fn clamp_effort_for_model(effort: EffortLevel, model: &ModelOption) -> EffortLevel {
    if effort == EffortLevel::Max && !model.supports_max_effort {
        EffortLevel::High
    } else {
        effort
    }
}

fn model_label_from_value(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return "Unknown model".to_string();
    }
    trimmed
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = String::new();
                    word.extend(first.to_uppercase());
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 创建默认模型列表。
pub fn default_models() -> Vec<ModelOption> {
    poem_utils::model_registry::global_registry()
        .list_by_provider("anthropic")
        .iter()
        .map(|m| {
            let mut option = ModelOption::new(&m.id, &m.name).with_description(&m.description);
            if m.id.contains("opus") {
                option = option.with_max_effort();
            } else if m.id.contains("haiku") {
                option = option.as_fast_mode();
            } else {
                option = option.with_effort();
            }
            option
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_models() -> Vec<ModelOption> {
        vec![
            ModelOption::new("m1", "Model 1")
                .with_description("First model")
                .with_effort(),
            ModelOption::new("m2", "Model 2")
                .with_description("Second model")
                .as_fast_mode(),
            ModelOption::new("m3", "Model 3")
                .with_description("Third model")
                .with_max_effort(),
        ]
    }

    #[test]
    fn model_option_builder() {
        let opt = ModelOption::new("test", "Test Model")
            .with_description("A test model")
            .with_effort();
        assert_eq!(opt.value, "test");
        assert_eq!(opt.label, "Test Model");
        assert!(opt.supports_effort);
        assert!(!opt.is_fast_mode);
    }

    #[test]
    fn effort_level_cycle() {
        assert_eq!(EffortLevel::Low.next(), EffortLevel::Medium);
        assert_eq!(EffortLevel::Medium.next(), EffortLevel::High);
        assert_eq!(EffortLevel::High.next(), EffortLevel::Max);
        assert_eq!(EffortLevel::Max.next(), EffortLevel::Low);
    }

    #[test]
    fn effort_level_parse() {
        assert_eq!(EffortLevel::parse("low"), Some(EffortLevel::Low));
        assert_eq!(EffortLevel::parse("HIGH"), Some(EffortLevel::High));
        assert_eq!(EffortLevel::parse("unknown"), None);
    }

    #[test]
    fn model_picker_new() {
        let state = ModelPickerState::new(sample_models());
        assert_eq!(state.models.len(), 3);
        assert_eq!(state.selected, 0);
        assert!(!state.done);
        assert!(!state.cancelled);
    }

    #[test]
    fn model_picker_initial() {
        let state = ModelPickerState::new(sample_models()).with_initial("m2");
        assert_eq!(state.selected, 1);
        assert_eq!(state.initial_value.as_deref(), Some("m2"));
    }

    #[test]
    fn model_picker_appends_unknown_initial_like_ts_current_model_option() {
        let state = ModelPickerState::new(sample_models()).with_initial("legacy-custom-model");

        assert_eq!(state.models.len(), 4);
        assert_eq!(state.selected, 3);
        let current = state.current_model().unwrap();
        assert_eq!(current.value, "legacy-custom-model");
        assert_eq!(current.label, "Legacy Custom Model");
        assert_eq!(current.description.as_deref(), Some("Current model"));
        assert!(current.is_current_unknown);
    }

    #[test]
    fn model_picker_no_preference_option_confirms_none_like_ts_default_model() {
        let mut state = ModelPickerState::new(sample_models()).with_no_preference(
            "Default (recommended)",
            "Use the default model for this account",
        );

        assert_eq!(state.selected, 0);
        let focused = state.current_model().unwrap();
        assert!(focused.is_no_preference);
        assert_eq!(focused.label, "Default (recommended)");

        state.confirm();

        assert!(state.done);
        assert!(state.selected_no_preference);
        assert_eq!(state.selected_value, None);
        assert_eq!(state.selected_effort, None);
    }

    #[test]
    fn model_picker_initial_no_preference_focuses_default_option_like_ts_null_initial() {
        let mut state = ModelPickerState::new(sample_models())
            .with_no_preference("Default (recommended)", "Use the default model")
            .with_initial_no_preference();

        assert_eq!(state.selected, 0);
        assert!(state.current_model().unwrap().is_no_preference);

        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Enter));

        assert!(state.selected_no_preference);
        assert_eq!(state.selected_value, None);
    }

    #[test]
    fn model_picker_no_preference_done_render_shows_selected_default_label() {
        let mut state = ModelPickerState::new(sample_models())
            .with_no_preference("Default (recommended)", "Use the default model");
        state.confirm();

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));

        assert!(output.contains("Selected: Default (recommended)"));
    }

    #[test]
    fn model_picker_navigation() {
        let mut state = ModelPickerState::new(sample_models());
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_down(); // 应该停在 2
        assert_eq!(state.selected, 2);
        state.move_up();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn model_picker_effort_cycle() {
        let mut state = ModelPickerState::new(sample_models());
        assert!(state.effort.is_none());
        state.cycle_effort();
        assert_eq!(state.effort, Some(EffortLevel::High));
        assert!(state.effort_toggled);
        state.cycle_effort();
        assert_eq!(state.effort, Some(EffortLevel::Low));
    }

    #[test]
    fn model_picker_effort_arrows_skip_max_when_focused_model_does_not_support_max_like_ts() {
        let mut state = ModelPickerState::new(sample_models());
        state.effort = Some(EffortLevel::High);

        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Right));
        assert_eq!(state.effort, Some(EffortLevel::Low));

        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Left));
        assert_eq!(state.effort, Some(EffortLevel::High));
    }

    #[test]
    fn model_picker_effort_cycle_is_disabled_for_models_without_effort_like_ts() {
        let mut state = ModelPickerState::new(sample_models());
        state.selected = 1;
        state.effort = Some(EffortLevel::High);

        state.cycle_effort();

        assert_eq!(state.effort, Some(EffortLevel::High));
        assert!(!state.effort_toggled);
    }

    #[test]
    fn model_picker_fast_mode() {
        let mut state = ModelPickerState::new(sample_models());
        assert!(!state.fast_mode);
        state.toggle_fast_mode();
        assert!(state.fast_mode);
        state.toggle_fast_mode();
        assert!(!state.fast_mode);
    }

    #[test]
    fn model_picker_confirm() {
        let mut state = ModelPickerState::new(sample_models());
        state.selected = 0;
        state.effort = Some(EffortLevel::High);
        state.effort_toggled = true;
        state.confirm();
        assert!(state.done);
        assert_eq!(state.selected_value.as_deref(), Some("m1"));
        assert_eq!(state.selected_effort, Some(EffortLevel::High));
    }

    #[test]
    fn model_picker_confirm_omits_effort_until_user_toggles_like_ts() {
        let mut state = ModelPickerState::new(sample_models());
        state.selected = 0;
        state.effort = Some(EffortLevel::High);

        state.confirm();

        assert_eq!(state.selected_value.as_deref(), Some("m1"));
        assert_eq!(state.selected_effort, None);
    }

    #[test]
    fn model_picker_confirm_omits_effort_for_models_without_effort_like_ts() {
        let mut state = ModelPickerState::new(sample_models());
        state.selected = 1;
        state.effort = Some(EffortLevel::High);
        state.effort_toggled = true;

        state.confirm();

        assert_eq!(state.selected_value.as_deref(), Some("m2"));
        assert_eq!(state.selected_effort, None);
    }

    #[test]
    fn model_picker_cancel() {
        let mut state = ModelPickerState::new(sample_models());
        state.cancel();
        assert!(state.cancelled);
    }

    #[test]
    fn model_picker_render() {
        let state = ModelPickerState::new(sample_models());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Select Model"));
        assert!(output.contains("Model 1"));
        assert!(output.contains("Model 2"));
    }

    #[test]
    fn model_picker_render_done() {
        let mut state = ModelPickerState::new(sample_models());
        state.confirm();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Selected"));
    }

    #[test]
    fn default_models_exist() {
        let models = default_models();
        assert!(models.len() >= 3);
        assert!(models.iter().any(|m| m.value.contains("sonnet")));
        assert!(models.iter().any(|m| m.value.contains("opus")));
        assert!(models.iter().any(|m| m.value.contains("haiku")));
    }
}
