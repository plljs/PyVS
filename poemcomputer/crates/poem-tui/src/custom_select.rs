use crate::{KeyCode, KeyEvent, SelectOption, TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::t;
use std::cmp::min;
use std::collections::HashMap;

const DEFAULT_VISIBLE_OPTION_COUNT: usize = 5;

/// 自定义选择器动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomSelectAction {
    /// 确认选择。
    Confirmed(Vec<String>),
    /// 确认输入选项。
    ConfirmedInput { value: String, input: String },
    /// 取消。
    Cancelled,
    /// 选择变更。
    Changed,
    /// 按键被忽略。
    Ignored,
}

/// 选择项分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectGroup {
    /// 分组名。
    pub name: String,
    /// 选项。
    pub options: Vec<SelectOption>,
}

impl SelectGroup {
    /// 创建分组。
    pub fn new(name: impl Into<String>, options: Vec<SelectOption>) -> Self {
        Self {
            name: name.into(),
            options,
        }
    }
}

/// 自定义选择器状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSelectState {
    /// 所有选项（扁平化）。
    pub all_options: Vec<SelectOption>,
    /// 分组（可选）。
    pub groups: Vec<SelectGroup>,
    /// 过滤文本。
    pub filter: String,
    /// 当前选中索引（过滤后列表中）。
    pub selected_index: usize,
    /// 是否多选模式。
    pub multi: bool,
    /// 多选选中的值。
    pub selected_values: Vec<String>,
    /// 是否取消。
    pub cancelled: bool,
    /// 占位文本。
    pub placeholder: String,
    /// 当前处于输入模式的选项值。
    pub input_mode_value: Option<String>,
    /// 输入选项的当前文本。
    pub input_values: HashMap<String, String>,
}

impl CustomSelectState {
    /// 创建单选选择器。
    pub fn new(options: Vec<SelectOption>) -> Result<Self, TuiError> {
        if options.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.selectorRequiresAtLeastOneOption"),
            });
        }
        Ok(Self {
            all_options: options,
            groups: Vec::new(),
            filter: String::new(),
            selected_index: 0,
            multi: false,
            selected_values: Vec::new(),
            cancelled: false,
            placeholder: "Type to filter...".to_string(),
            input_mode_value: None,
            input_values: HashMap::new(),
        })
    }

    /// 创建多选选择器。
    pub fn new_multi(options: Vec<SelectOption>) -> Result<Self, TuiError> {
        let mut state = Self::new(options)?;
        state.multi = true;
        Ok(state)
    }

    /// 创建分组选择器。
    pub fn new_grouped(groups: Vec<SelectGroup>) -> Result<Self, TuiError> {
        if groups.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.selectorRequiresAtLeastOneGroup"),
            });
        }
        let all_options: Vec<SelectOption> =
            groups.iter().flat_map(|g| g.options.clone()).collect();
        if all_options.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.selectorRequiresAtLeastOneOption"),
            });
        }
        Ok(Self {
            all_options,
            groups,
            filter: String::new(),
            selected_index: 0,
            multi: false,
            selected_values: Vec::new(),
            cancelled: false,
            placeholder: "Type to filter...".to_string(),
            input_mode_value: None,
            input_values: HashMap::new(),
        })
    }

    /// 设置占位文本。
    pub fn with_placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// 返回过滤后的选项。
    pub fn filtered_options(&self) -> Vec<&SelectOption> {
        let needle = self.filter.to_ascii_lowercase();
        self.all_options
            .iter()
            .filter(|opt| {
                needle.is_empty()
                    || opt.label.to_ascii_lowercase().contains(&needle)
                    || opt.value.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// 返回当前过滤列表中聚焦选项的值。
    pub fn focused_value(&self) -> Option<&str> {
        self.filtered_options()
            .get(self.selected_index)
            .map(|opt| opt.value.as_str())
    }

    /// 当前是否处于输入选项编辑模式。
    pub fn is_in_input_mode(&self) -> bool {
        let Some(input_value) = &self.input_mode_value else {
            return false;
        };
        self.focused_value() == Some(input_value.as_str())
    }

    /// 返回指定输入选项的当前输入值。
    pub fn input_value(&self, value: &str) -> Option<&str> {
        self.input_values.get(value).map(String::as_str)
    }

    fn selected_option(&self) -> Option<&SelectOption> {
        self.filtered_options().get(self.selected_index).copied()
    }

    fn ensure_input_value(&mut self, option_value: &str) {
        if self.input_values.contains_key(option_value) {
            return;
        }
        let initial_value = self
            .all_options
            .iter()
            .find(|opt| opt.value == option_value)
            .and_then(|opt| opt.initial_value.clone())
            .unwrap_or_default();
        self.input_values
            .insert(option_value.to_string(), initial_value);
    }

    fn toggle_input_mode_for_focused_option(&mut self) -> CustomSelectAction {
        let Some(option) = self.selected_option().cloned() else {
            return CustomSelectAction::Ignored;
        };
        if option.disabled || !option.input {
            return CustomSelectAction::Ignored;
        }
        if self.input_mode_value.as_deref() == Some(option.value.as_str()) {
            self.input_mode_value = None;
        } else {
            self.ensure_input_value(&option.value);
            self.input_mode_value = Some(option.value);
        }
        CustomSelectAction::Changed
    }

    fn confirm_input_option(&mut self, option: &SelectOption) -> CustomSelectAction {
        self.ensure_input_value(&option.value);
        let input = self
            .input_values
            .get(&option.value)
            .cloned()
            .unwrap_or_default();
        if input.trim().is_empty() && !option.allow_empty_submit_to_cancel {
            self.input_mode_value = Some(option.value.clone());
            return CustomSelectAction::Changed;
        }
        self.input_mode_value = None;
        CustomSelectAction::ConfirmedInput {
            value: option.value.clone(),
            input,
        }
    }

    fn push_input_char(&mut self, ch: char) -> CustomSelectAction {
        let Some(option_value) = self.input_mode_value.clone() else {
            return CustomSelectAction::Ignored;
        };
        self.ensure_input_value(&option_value);
        if let Some(input) = self.input_values.get_mut(&option_value) {
            input.push(ch);
        }
        CustomSelectAction::Changed
    }

    fn pop_input_char(&mut self) -> CustomSelectAction {
        let Some(option_value) = self.input_mode_value.clone() else {
            return CustomSelectAction::Ignored;
        };
        self.ensure_input_value(&option_value);
        if let Some(input) = self.input_values.get_mut(&option_value) {
            input.pop();
        }
        CustomSelectAction::Changed
    }

    /// 应用按键事件。
    pub fn apply_key(&mut self, event: &KeyEvent) -> CustomSelectAction {
        if self.cancelled {
            return CustomSelectAction::Cancelled;
        }
        if self.is_in_input_mode() {
            match event.code {
                KeyCode::Tab => return self.toggle_input_mode_for_focused_option(),
                KeyCode::Enter => {
                    if let Some(option) = self.selected_option().cloned() {
                        return self.confirm_input_option(&option);
                    }
                    return CustomSelectAction::Ignored;
                }
                KeyCode::Backspace => return self.pop_input_char(),
                KeyCode::Char(ch) if !event.modifiers.ctrl => return self.push_input_char(ch),
                _ => {}
            }
        }
        match event.code {
            KeyCode::Escape => {
                self.cancelled = true;
                CustomSelectAction::Cancelled
            }
            KeyCode::Up => {
                let count = self.filtered_options().len();
                if count > 0 {
                    self.selected_index = if self.selected_index == 0 {
                        count - 1
                    } else {
                        self.selected_index.saturating_sub(1)
                    };
                }
                self.input_mode_value = None;
                CustomSelectAction::Changed
            }
            KeyCode::Down => {
                let count = self.filtered_options().len();
                if count > 0 {
                    self.selected_index = (self.selected_index + 1) % count;
                }
                self.input_mode_value = None;
                CustomSelectAction::Changed
            }
            KeyCode::PageUp => {
                let count = self.filtered_options().len();
                if count > 0 {
                    self.selected_index = self
                        .selected_index
                        .saturating_sub(DEFAULT_VISIBLE_OPTION_COUNT);
                }
                CustomSelectAction::Changed
            }
            KeyCode::PageDown => {
                let count = self.filtered_options().len();
                if count > 0 {
                    self.selected_index = min(
                        self.selected_index + DEFAULT_VISIBLE_OPTION_COUNT,
                        count.saturating_sub(1),
                    );
                }
                CustomSelectAction::Changed
            }
            KeyCode::Home => {
                self.selected_index = 0;
                self.input_mode_value = None;
                CustomSelectAction::Changed
            }
            KeyCode::End => {
                self.selected_index = self.filtered_options().len().saturating_sub(1);
                self.input_mode_value = None;
                CustomSelectAction::Changed
            }
            KeyCode::Tab => self.toggle_input_mode_for_focused_option(),
            KeyCode::Enter => {
                if self.multi {
                    // 多选模式：Enter 确认所有选中项
                    if self.selected_values.is_empty() {
                        // 如果没有选中任何项，选中当前项
                        if let Some(opt) = self
                            .filtered_options()
                            .get(self.selected_index)
                            .filter(|opt| !opt.disabled)
                        {
                            self.selected_values.push(opt.value.clone());
                        }
                    }
                    CustomSelectAction::Confirmed(self.selected_values.clone())
                } else if let Some(opt) = self
                    .filtered_options()
                    .get(self.selected_index)
                    .filter(|opt| !opt.disabled)
                    .copied()
                    .cloned()
                {
                    if opt.input {
                        return self.confirm_input_option(&opt);
                    }
                    CustomSelectAction::Confirmed(vec![opt.value.clone()])
                } else {
                    CustomSelectAction::Ignored
                }
            }
            KeyCode::Char(' ') if self.multi => {
                // 多选模式：空格切换选中
                if let Some(opt) = self
                    .filtered_options()
                    .get(self.selected_index)
                    .filter(|opt| !opt.disabled)
                {
                    let value = &opt.value;
                    if let Some(pos) = self.selected_values.iter().position(|v| v == value) {
                        self.selected_values.remove(pos);
                    } else {
                        self.selected_values.push(value.clone());
                    }
                }
                CustomSelectAction::Changed
            }
            KeyCode::Char(ch) if !event.modifiers.ctrl && ch.is_ascii_digit() => {
                let Some(index) = numeric_option_index(ch) else {
                    return CustomSelectAction::Ignored;
                };
                let Some(opt) = self.all_options.get(index).cloned() else {
                    return CustomSelectAction::Ignored;
                };
                if opt.disabled {
                    return CustomSelectAction::Ignored;
                }
                if opt.input {
                    self.ensure_input_value(&opt.value);
                    let current_value = self
                        .input_values
                        .get(&opt.value)
                        .cloned()
                        .unwrap_or_default();
                    if !current_value.trim().is_empty() || opt.allow_empty_submit_to_cancel {
                        return CustomSelectAction::ConfirmedInput {
                            value: opt.value.clone(),
                            input: current_value,
                        };
                    }
                    if let Some(filtered_index) = self
                        .filtered_options()
                        .iter()
                        .position(|filtered| filtered.value == opt.value)
                    {
                        self.selected_index = filtered_index;
                    }
                    self.input_mode_value = Some(opt.value.clone());
                    return CustomSelectAction::Changed;
                }
                if self.multi {
                    let value = &opt.value;
                    if let Some(pos) = self.selected_values.iter().position(|v| v == value) {
                        self.selected_values.remove(pos);
                    } else {
                        self.selected_values.push(value.clone());
                    }
                    CustomSelectAction::Changed
                } else {
                    CustomSelectAction::Confirmed(vec![opt.value.clone()])
                }
            }
            KeyCode::Char(ch) if !event.modifiers.ctrl => {
                self.filter.push(ch);
                self.selected_index = 0;
                CustomSelectAction::Changed
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected_index = 0;
                self.input_mode_value = None;
                CustomSelectAction::Changed
            }
            _ => CustomSelectAction::Ignored,
        }
    }

    /// 渲染选择器。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 过滤输入行
        let filter_display = if self.filter.is_empty() {
            UiNode::styled_text(&self.placeholder, TextStyle::dim())
        } else {
            UiNode::text(&self.filter)
        };
        rows.push(UiNode::row(vec![
            UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion)),
            filter_display,
        ]));
        rows.push(UiNode::EmptyLine);

        // 选项列表
        let filtered = self.filtered_options();
        if filtered.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("ui.text.7b10b3966368"),
                TextStyle::dim(),
            ));
        } else {
            for (i, opt) in filtered.iter().enumerate() {
                let pointer = if i == self.selected_index { "> " } else { "  " };
                let check = if self.multi {
                    if self.selected_values.contains(&opt.value) {
                        "● "
                    } else {
                        "○ "
                    }
                } else {
                    ""
                };
                let suffix = if opt.recommended {
                    " (recommended)"
                } else {
                    ""
                };
                let input_text = if opt.input {
                    let current_value = self
                        .input_values
                        .get(&opt.value)
                        .map(String::as_str)
                        .or(opt.initial_value.as_deref())
                        .unwrap_or_default();
                    let focused_input = i == self.selected_index
                        && self.input_mode_value.as_deref() == Some(&opt.value);
                    if current_value.is_empty() {
                        opt.placeholder
                            .as_deref()
                            .map(|placeholder| format!(": {placeholder}"))
                            .unwrap_or_default()
                    } else if focused_input {
                        format!(": {current_value}|")
                    } else {
                        format!(": {current_value}")
                    }
                } else {
                    String::new()
                };
                let style = if i == self.selected_index {
                    TextStyle::color(TuiColor::Suggestion)
                } else if opt.disabled {
                    TextStyle::dim()
                } else {
                    TextStyle::default()
                };
                rows.push(UiNode::styled_text(
                    format!("{pointer}{check}{}{input_text}{suffix}", opt.label),
                    style,
                ));
            }
        }

        // 多选提示
        if self.multi {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.165024d05989",
                    &[("p0", &format!("{}", self.selected_values.len()))],
                ),
                TextStyle::dim(),
            ));
        }

        UiNode::column(rows)
    }
}

/// FuzzyPicker 状态。
///
/// 轻量级模糊选择器，用于快速选择。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyPickerState {
    /// 选项。
    pub options: Vec<SelectOption>,
    /// 过滤文本。
    pub filter: String,
    /// 选中索引。
    pub selected_index: usize,
    /// 是否取消。
    pub cancelled: bool,
}

impl FuzzyPickerState {
    /// 创建 FuzzyPicker。
    pub fn new(options: Vec<SelectOption>) -> Self {
        Self {
            options,
            filter: String::new(),
            selected_index: 0,
            cancelled: false,
        }
    }

    /// 返回过滤后的选项。
    pub fn filtered(&self) -> Vec<&SelectOption> {
        let needle = self.filter.to_ascii_lowercase();
        self.options
            .iter()
            .filter(|opt| {
                needle.is_empty()
                    || opt.label.to_ascii_lowercase().contains(&needle)
                    || opt.value.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) -> Option<String> {
        match event.code {
            KeyCode::Escape => {
                self.cancelled = true;
                None
            }
            KeyCode::Up => {
                let count = self.filtered().len();
                if count > 0 {
                    self.selected_index = if self.selected_index == 0 {
                        count - 1
                    } else {
                        self.selected_index.saturating_sub(1)
                    };
                }
                None
            }
            KeyCode::Down => {
                let count = self.filtered().len();
                if count > 0 {
                    self.selected_index = (self.selected_index + 1) % count;
                }
                None
            }
            KeyCode::PageUp => {
                let count = self.filtered().len();
                if count > 0 {
                    self.selected_index = self
                        .selected_index
                        .saturating_sub(DEFAULT_VISIBLE_OPTION_COUNT);
                }
                None
            }
            KeyCode::PageDown => {
                let count = self.filtered().len();
                if count > 0 {
                    self.selected_index = min(
                        self.selected_index + DEFAULT_VISIBLE_OPTION_COUNT,
                        count.saturating_sub(1),
                    );
                }
                None
            }
            KeyCode::Enter => self
                .filtered()
                .get(self.selected_index)
                .map(|opt| opt.value.clone()),
            KeyCode::Char(ch) if !event.modifiers.ctrl => {
                self.filter.push(ch);
                self.selected_index = 0;
                None
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected_index = 0;
                None
            }
            _ => None,
        }
    }

    /// 渲染 FuzzyPicker。
    pub fn render(&self, visible_rows: usize) -> UiNode {
        let mut rows = Vec::new();

        // 过滤行
        rows.push(UiNode::row(vec![
            UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::text(&self.filter),
        ]));

        // 选项
        let filtered = self.filtered();
        for (i, opt) in filtered.iter().take(visible_rows).enumerate() {
            let pointer = if i == self.selected_index { "> " } else { "  " };
            let style = if i == self.selected_index {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(
                format!("{pointer}{}", opt.label),
                style,
            ));
        }

        UiNode::column(rows)
    }
}

fn numeric_option_index(ch: char) -> Option<usize> {
    let digit = ch.to_digit(10)? as usize;
    digit.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_options() -> Vec<SelectOption> {
        vec![
            SelectOption::new("rust", "Rust", true),
            SelectOption::new("python", "Python", false),
            SelectOption::new("typescript", "TypeScript", false),
            SelectOption::new("go", "Go", false),
        ]
    }

    fn sample_input_options() -> Vec<SelectOption> {
        vec![
            SelectOption::new("preset", "Preset", false),
            SelectOption::new("custom", "Custom", false)
                .with_input("")
                .with_placeholder("Type a value"),
            SelectOption::new("prefilled", "Prefilled", false).with_input("saved value"),
            SelectOption::new("cancel", "Cancel input", false)
                .with_input("")
                .with_allow_empty_submit_to_cancel(true),
        ]
    }

    #[test]
    fn custom_select_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CustomSelectState::new(sample_options()).unwrap();
        assert_eq!(state.all_options.len(), 4);
        assert!(!state.multi);
        assert!(state.filter.is_empty());
    }

    #[test]
    fn custom_select_multi() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CustomSelectState::new_multi(sample_options()).unwrap();
        assert!(state.multi);
    }

    #[test]
    fn custom_select_rejects_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(CustomSelectState::new(vec![]).is_err());
    }

    #[test]
    fn custom_select_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();
        state.apply_key(&KeyEvent::char('p'));
        state.apply_key(&KeyEvent::char('y'));
        let filtered = state.filtered_options();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].value, "python");
    }

    #[test]
    fn custom_select_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.selected_index, 1);
        state.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(state.selected_index, 0);
    }

    #[test]
    fn custom_select_navigation_wraps_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();

        state.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(state.selected_index, 3);

        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.selected_index, 0);
    }

    #[test]
    fn custom_select_page_keys_match_ts_default_page_size() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(vec![
            SelectOption::new("0", "Zero", false),
            SelectOption::new("1", "One", false),
            SelectOption::new("2", "Two", false),
            SelectOption::new("3", "Three", false),
            SelectOption::new("4", "Four", false),
            SelectOption::new("5", "Five", false),
            SelectOption::new("6", "Six", false),
        ])
        .unwrap();

        state.apply_key(&KeyEvent::plain(KeyCode::PageDown));
        assert_eq!(state.selected_index, 5);

        state.apply_key(&KeyEvent::plain(KeyCode::PageDown));
        assert_eq!(state.selected_index, 6);

        state.apply_key(&KeyEvent::plain(KeyCode::PageUp));
        assert_eq!(state.selected_index, 1);

        state.apply_key(&KeyEvent::plain(KeyCode::PageUp));
        assert_eq!(state.selected_index, 0);
    }

    #[test]
    fn custom_select_confirm_single() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();
        let action = state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(
            action,
            CustomSelectAction::Confirmed(vec!["rust".to_string()])
        );
    }

    #[test]
    fn custom_select_digit_key_submits_original_option_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();
        state.apply_key(&KeyEvent::char('p'));
        assert_eq!(state.filtered_options()[0].value, "python");

        let action = state.apply_key(&KeyEvent::char('3'));
        assert_eq!(
            action,
            CustomSelectAction::Confirmed(vec!["typescript".to_string()])
        );
        assert_eq!(state.filter, "p");
    }

    #[test]
    fn custom_select_digit_zero_and_out_of_range_are_consumed_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();

        assert_eq!(
            state.apply_key(&KeyEvent::char('0')),
            CustomSelectAction::Ignored
        );
        assert!(state.filter.is_empty());

        assert_eq!(
            state.apply_key(&KeyEvent::char('9')),
            CustomSelectAction::Ignored
        );
        assert!(state.filter.is_empty());
    }

    #[test]
    fn custom_select_disabled_option_cannot_be_submitted_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(vec![
            SelectOption::new("rust", "Rust", false).with_disabled(true),
            SelectOption::new("go", "Go", false),
        ])
        .unwrap();

        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Enter)),
            CustomSelectAction::Ignored
        );
        assert_eq!(
            state.apply_key(&KeyEvent::char('1')),
            CustomSelectAction::Ignored
        );

        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Enter)),
            CustomSelectAction::Confirmed(vec!["go".to_string()])
        );
    }

    #[test]
    fn custom_select_tab_toggles_input_option_mode_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_input_options()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.focused_value(), Some("custom"));

        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Tab)),
            CustomSelectAction::Changed
        );
        assert!(state.is_in_input_mode());
        assert_eq!(state.input_mode_value.as_deref(), Some("custom"));
        assert_eq!(state.input_value("custom"), Some(""));

        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Tab)),
            CustomSelectAction::Changed
        );
        assert!(!state.is_in_input_mode());
    }

    #[test]
    fn custom_select_input_mode_types_digits_instead_of_numeric_select_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_input_options()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));

        assert_eq!(
            state.apply_key(&KeyEvent::char('1')),
            CustomSelectAction::Changed
        );
        assert_eq!(
            state.apply_key(&KeyEvent::char('2')),
            CustomSelectAction::Changed
        );
        assert_eq!(state.input_value("custom"), Some("12"));
        assert_eq!(state.selected_index, 1);

        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Enter)),
            CustomSelectAction::ConfirmedInput {
                value: "custom".to_string(),
                input: "12".to_string(),
            }
        );
    }

    #[test]
    fn custom_select_empty_input_enter_stays_in_input_until_value_or_cancel_allowed() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_input_options()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));

        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Enter)),
            CustomSelectAction::Changed
        );
        assert!(state.is_in_input_mode());

        state.apply_key(&KeyEvent::plain(KeyCode::End));
        assert_eq!(state.focused_value(), Some("cancel"));
        assert_eq!(
            state.apply_key(&KeyEvent::plain(KeyCode::Enter)),
            CustomSelectAction::ConfirmedInput {
                value: "cancel".to_string(),
                input: String::new(),
            }
        );
    }

    #[test]
    fn custom_select_digit_key_prefilled_input_auto_submits_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_input_options()).unwrap();

        assert_eq!(
            state.apply_key(&KeyEvent::char('3')),
            CustomSelectAction::ConfirmedInput {
                value: "prefilled".to_string(),
                input: "saved value".to_string(),
            }
        );
        assert!(!state.is_in_input_mode());
    }

    #[test]
    fn custom_select_input_option_render_shows_value_and_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_input_options()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        state.apply_key(&KeyEvent::char('x'));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Custom: x|"));
    }

    #[test]
    fn custom_select_multi_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new_multi(sample_options()).unwrap();
        state.apply_key(&KeyEvent::char(' ')); // toggle first
        assert_eq!(state.selected_values, vec!["rust"]);
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        state.apply_key(&KeyEvent::char(' ')); // toggle second
        assert_eq!(state.selected_values, vec!["rust", "python"]);
        state.apply_key(&KeyEvent::char(' ')); // untoggle second
        assert_eq!(state.selected_values, vec!["rust"]);
    }

    #[test]
    fn custom_select_multi_digit_key_toggles_original_option_like_ts_select_multi() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new_multi(sample_options()).unwrap();
        state.apply_key(&KeyEvent::char('p'));
        assert_eq!(state.filtered_options()[0].value, "python");

        assert_eq!(
            state.apply_key(&KeyEvent::char('3')),
            CustomSelectAction::Changed
        );
        assert_eq!(state.selected_values, vec!["typescript"]);
        assert_eq!(state.filter, "p");

        state.apply_key(&KeyEvent::char('3'));
        assert!(state.selected_values.is_empty());
        assert_eq!(state.filter, "p");
    }

    #[test]
    fn custom_select_multi_disabled_option_cannot_be_toggled_like_ts_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new_multi(vec![
            SelectOption::new("rust", "Rust", false).with_disabled(true),
            SelectOption::new("go", "Go", false),
        ])
        .unwrap();

        assert_eq!(
            state.apply_key(&KeyEvent::char(' ')),
            CustomSelectAction::Changed
        );
        assert!(state.selected_values.is_empty());

        assert_eq!(
            state.apply_key(&KeyEvent::char('1')),
            CustomSelectAction::Ignored
        );
        assert!(state.selected_values.is_empty());

        state.apply_key(&KeyEvent::char('2'));
        assert_eq!(state.selected_values, vec!["go"]);
    }

    #[test]
    fn custom_select_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CustomSelectState::new(sample_options()).unwrap();
        let action = state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert_eq!(action, CustomSelectAction::Cancelled);
        assert!(state.cancelled);
    }

    #[test]
    fn custom_select_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CustomSelectState::new(sample_options()).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Rust (recommended)"));
        assert!(output.contains("Python"));
        assert!(output.contains("TypeScript"));
    }

    #[test]
    fn custom_select_grouped() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let groups = vec![
            SelectGroup::new(
                "Backend",
                vec![
                    SelectOption::new("rust", "Rust", false),
                    SelectOption::new("go", "Go", false),
                ],
            ),
            SelectGroup::new(
                "Frontend",
                vec![SelectOption::new("ts", "TypeScript", false)],
            ),
        ];
        let state = CustomSelectState::new_grouped(groups).unwrap();
        assert_eq!(state.all_options.len(), 3);
        assert_eq!(state.groups.len(), 2);
    }

    #[test]
    fn fuzzy_picker_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut picker = FuzzyPickerState::new(sample_options());
        let selected = picker.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(selected, Some("rust".to_string()));
    }

    #[test]
    fn fuzzy_picker_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut picker = FuzzyPickerState::new(sample_options());
        picker.apply_key(&KeyEvent::char('g'));
        let selected = picker.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(selected, Some("go".to_string()));
    }

    #[test]
    fn fuzzy_picker_navigation_wraps_and_pages() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut picker = FuzzyPickerState::new(vec![
            SelectOption::new("0", "Zero", false),
            SelectOption::new("1", "One", false),
            SelectOption::new("2", "Two", false),
            SelectOption::new("3", "Three", false),
            SelectOption::new("4", "Four", false),
            SelectOption::new("5", "Five", false),
            SelectOption::new("6", "Six", false),
        ]);

        picker.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(picker.selected_index, 6);

        picker.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(picker.selected_index, 0);

        picker.apply_key(&KeyEvent::plain(KeyCode::PageDown));
        assert_eq!(picker.selected_index, 5);

        picker.apply_key(&KeyEvent::plain(KeyCode::PageUp));
        assert_eq!(picker.selected_index, 0);
    }

    #[test]
    fn fuzzy_picker_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut picker = FuzzyPickerState::new(sample_options());
        picker.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(picker.cancelled);
    }

    #[test]
    fn fuzzy_picker_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let picker = FuzzyPickerState::new(sample_options());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&picker.render(5));
        assert!(output.contains("Rust"));
        assert!(output.contains("Python"));
    }
}
