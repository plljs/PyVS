use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language, t};

/// 设置项类型。
#[derive(Debug, Clone, PartialEq)]
pub enum SettingItemType {
    /// 开关。
    Toggle(bool),
    /// 选择。
    Select(Vec<String>, usize),
    /// 文本。
    Text(String),
    /// 数字。
    Number(f64),
    /// 按钮（动作）。
    Button,
}

/// 设置项。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingItem {
    /// 键。
    pub key: String,
    /// 标签。
    pub label: String,
    /// 说明。
    pub description: Option<String>,
    /// 值类型。
    pub value_type: SettingItemType,
    /// 是否禁用。
    pub disabled: bool,
}

impl SettingItem {
    /// 创建开关设置。
    pub fn toggle(key: impl Into<String>, label: impl Into<String>, value: bool) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            value_type: SettingItemType::Toggle(value),
            disabled: false,
        }
    }

    /// 创建选择设置。
    pub fn select(
        key: impl Into<String>,
        label: impl Into<String>,
        options: Vec<String>,
        selected: usize,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            value_type: SettingItemType::Select(options, selected),
            disabled: false,
        }
    }

    /// 创建文本设置。
    pub fn text(
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            value_type: SettingItemType::Text(value.into()),
            disabled: false,
        }
    }

    /// 创建数字设置。
    pub fn number(key: impl Into<String>, label: impl Into<String>, value: f64) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            value_type: SettingItemType::Number(value),
            disabled: false,
        }
    }

    /// 创建按钮设置。
    pub fn button(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            value_type: SettingItemType::Button,
            disabled: false,
        }
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置禁用。
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// 渲染设置项。
    pub fn render(&self, selected: bool) -> UiNode {
        self.render_for_locale(selected, get_language())
    }

    /// 使用指定语言渲染设置项。
    pub fn render_for_locale(&self, selected: bool, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let pointer = if selected { "> " } else { "  " };
        let style = if self.disabled {
            TextStyle::dim()
        } else if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };

        let value_str = match &self.value_type {
            SettingItemType::Toggle(on) => {
                if *on {
                    format!("[{}]", catalog.t(locale, "tui.settings.on"))
                } else {
                    format!("[{}]", catalog.t(locale, "tui.settings.off"))
                }
            }
            SettingItemType::Select(options, idx) => options.get(*idx).cloned().unwrap_or_default(),
            SettingItemType::Text(val) => {
                if val.starts_with("tui.settings.") {
                    catalog.t(locale, val)
                } else {
                    val.clone()
                }
            }
            SettingItemType::Number(val) => format!("{val}"),
            SettingItemType::Button => String::new(),
        };

        let label = if self.label.starts_with("tui.settings.") {
            catalog.t(locale, &self.label)
        } else {
            self.label.clone()
        };
        let main = if value_str.is_empty() {
            format!("{pointer}{label}")
        } else {
            format!("{pointer}{label}: {value_str}")
        };

        let mut rows = vec![UiNode::styled_text(main, style)];
        if let Some(desc) = &self.description {
            let desc = if desc.starts_with("tui.settings.") {
                catalog.t(locale, desc)
            } else {
                desc.clone()
            };
            rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
        }
        UiNode::column(rows)
    }
}

/// 设置分组。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsSection {
    /// 分组名。
    pub name: String,
    /// 设置项。
    pub items: Vec<SettingItem>,
}

impl SettingsSection {
    /// 创建分组。
    pub fn new(name: impl Into<String>, items: Vec<SettingItem>) -> Self {
        Self {
            name: name.into(),
            items,
        }
    }
}

/// 设置页状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsPageState {
    /// 分组。
    pub sections: Vec<SettingsSection>,
    /// 选中的分组索引。
    pub selected_section: usize,
    /// 选中的项索引。
    pub selected_item: usize,
    /// 是否取消。
    pub cancelled: bool,
}

impl SettingsPageState {
    /// 创建设置页。
    pub fn new(sections: Vec<SettingsSection>) -> Result<Self, TuiError> {
        if sections.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.settingsPageRequiresGroup"),
            });
        }
        Ok(Self {
            sections,
            selected_section: 0,
            selected_item: 0,
            cancelled: false,
        })
    }

    /// 返回当前选中项。
    pub fn current_item(&self) -> Option<&SettingItem> {
        self.sections
            .get(self.selected_section)?
            .items
            .get(self.selected_item)
    }

    /// 切换当前开关。
    pub fn toggle_current(&mut self) {
        if let Some(item) = self
            .sections
            .get_mut(self.selected_section)
            .and_then(|s| s.items.get_mut(self.selected_item))
            && let SettingItemType::Toggle(ref mut on) = item.value_type
        {
            *on = !*on;
        }
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        let section = &self.sections[self.selected_section];
        if self.selected_item + 1 < section.items.len() {
            self.selected_item += 1;
        } else if self.selected_section + 1 < self.sections.len() {
            self.selected_section += 1;
            self.selected_item = 0;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected_item > 0 {
            self.selected_item -= 1;
        } else if self.selected_section > 0 {
            self.selected_section -= 1;
            self.selected_item = self.sections[self.selected_section].items.len() - 1;
        }
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => {
                self.cancelled = true;
            }
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.toggle_current();
            }
            _ => {}
        }
    }

    /// 渲染设置页。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 使用指定语言渲染设置页。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "tui.settings.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        for (si, section) in self.sections.iter().enumerate() {
            let name = if section.name.starts_with("tui.settings.") {
                catalog.t(locale, &section.name)
            } else {
                section.name.clone()
            };
            rows.push(UiNode::styled_text(name, TextStyle::bold()));
            for (ii, item) in section.items.iter().enumerate() {
                let selected = si == self.selected_section && ii == self.selected_item;
                rows.push(item.render_for_locale(selected, locale));
            }
            rows.push(UiNode::EmptyLine);
        }

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.settings.navigationHint"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 渲染简单设置页（向后兼容）。
pub fn settings_screen_simple(model: &str, locale: &str, theme: &str) -> UiNode {
    UiNode::column(vec![
        UiNode::styled_text(t("tui.settings.title"), TextStyle::bold()),
        UiNode::text(poem_i18n::t_with_params(
            "tui.settings.modelValue",
            &[("model", model)],
        )),
        UiNode::text(poem_i18n::t_with_params(
            "tui.settings.localeValue",
            &[("locale", locale)],
        )),
        UiNode::text(poem_i18n::t_with_params(
            "tui.settings.themeValue",
            &[("theme", theme)],
        )),
    ])
}

/// 模型信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// 模型 ID。
    pub id: String,
    /// 显示名称。
    pub display_name: String,
    /// 模型描述。
    pub description: Option<String>,
    /// 最大 token 数。
    pub max_tokens: Option<u64>,
    /// 是否可用。
    pub available: bool,
}

impl ModelInfo {
    /// 创建模型信息。
    pub fn new(id: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            description: None,
            max_tokens: None,
            available: true,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置最大 token 数。
    pub fn with_max_tokens(mut self, tokens: u64) -> Self {
        self.max_tokens = Some(tokens);
        self
    }

    /// 设置不可用。
    pub fn unavailable(mut self) -> Self {
        self.available = false;
        self
    }
}

/// 模型选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPickerState {
    /// 可用模型列表。
    pub models: Vec<ModelInfo>,
    /// 当前选中索引。
    pub selected: usize,
    /// 过滤文本。
    pub filter: String,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已选择。
    pub chosen: bool,
}

impl ModelPickerState {
    /// 创建模型选择器。
    pub fn new(models: Vec<ModelInfo>) -> Result<Self, TuiError> {
        if models.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.modelListEmpty"),
            });
        }
        Ok(Self {
            models,
            selected: 0,
            filter: String::new(),
            cancelled: false,
            chosen: false,
        })
    }

    /// 获取过滤后的模型列表。
    pub fn filtered_models(&self) -> Vec<(usize, &ModelInfo)> {
        if self.filter.is_empty() {
            return self.models.iter().enumerate().collect();
        }
        let filter_lower = self.filter.to_lowercase();
        self.models
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.id.to_lowercase().contains(&filter_lower)
                    || m.display_name.to_lowercase().contains(&filter_lower)
            })
            .collect()
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        let filtered = self.filtered_models();
        if !filtered.is_empty() {
            let current_pos = filtered
                .iter()
                .position(|(i, _)| *i == self.selected)
                .unwrap_or(0);
            let next_pos = (current_pos + 1) % filtered.len();
            self.selected = filtered[next_pos].0;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        let filtered = self.filtered_models();
        if !filtered.is_empty() {
            let current_pos = filtered
                .iter()
                .position(|(i, _)| *i == self.selected)
                .unwrap_or(0);
            let prev_pos = if current_pos == 0 {
                filtered.len() - 1
            } else {
                current_pos - 1
            };
            self.selected = filtered[prev_pos].0;
        }
    }

    /// 选择当前模型。
    pub fn choose(&mut self) {
        if let Some(model) = self.models.get(self.selected)
            && model.available
        {
            self.chosen = true;
        }
    }

    /// 获取选中的模型。
    pub fn selected_model(&self) -> Option<&ModelInfo> {
        self.models.get(self.selected)
    }

    /// 输入过滤字符。
    pub fn input_char(&mut self, ch: char) {
        self.filter.push(ch);
        // 重新选择第一个匹配项
        let filtered = self.filtered_models();
        if !filtered.is_empty() {
            self.selected = filtered[0].0;
        }
    }

    /// 退格删除过滤字符。
    pub fn backspace(&mut self) {
        self.filter.pop();
        // 重新选择第一个匹配项
        let filtered = self.filtered_models();
        if !filtered.is_empty() {
            self.selected = filtered[0].0;
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => self.choose(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Char(ch) => self.input_char(ch),
            _ => {}
        }
    }

    /// 渲染模型选择器。
    pub fn render(&self) -> UiNode {
        let mut rows = vec![
            UiNode::styled_text(poem_i18n::t("ui.text.1afed6a81a25"), TextStyle::bold()),
            UiNode::EmptyLine,
            // 过滤框
            UiNode::row(vec![
                UiNode::styled_text("🔍 ", TextStyle::default()),
                UiNode::text(&self.filter),
                UiNode::styled_text("█", TextStyle::dim()),
            ]),
            UiNode::EmptyLine,
        ];

        // 模型列表
        let filtered = self.filtered_models();
        if filtered.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.a650c298cf44"),
                TextStyle::dim(),
            ));
        } else {
            for (i, model) in filtered.iter().take(10) {
                let selected = *i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let style = if !model.available {
                    TextStyle::dim()
                } else if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let max_tokens = model
                    .max_tokens
                    .map(|t| format!(" ({} tokens)", t))
                    .unwrap_or_default();
                let unavailable = if !model.available {
                    t("tui.settings.unavailable")
                } else {
                    String::new()
                };

                rows.push(UiNode::styled_text(
                    format!("{pointer}{}{max_tokens}{unavailable}", model.display_name),
                    style,
                ));

                if selected && let Some(desc) = &model.description {
                    rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.2b4b20146b2f"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 主题信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeInfo {
    /// 主题 ID。
    pub id: String,
    /// 显示名称。
    pub display_name: String,
    /// 主题描述。
    pub description: Option<String>,
    /// 是否为暗色主题。
    pub is_dark: bool,
}

impl ThemeInfo {
    /// 创建主题信息。
    pub fn new(id: impl Into<String>, display_name: impl Into<String>, is_dark: bool) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            description: None,
            is_dark,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }
}

/// 主题选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ThemePickerState {
    /// 可用主题列表。
    pub themes: Vec<ThemeInfo>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已选择。
    pub chosen: bool,
}

impl ThemePickerState {
    /// 创建主题选择器。
    pub fn new(themes: Vec<ThemeInfo>, current_id: &str) -> Result<Self, TuiError> {
        if themes.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.themeListEmpty"),
            });
        }
        let selected = themes.iter().position(|t| t.id == current_id).unwrap_or(0);
        Ok(Self {
            themes,
            selected,
            cancelled: false,
            chosen: false,
        })
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.themes.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 选择当前主题。
    pub fn choose(&mut self) {
        self.chosen = true;
    }

    /// 获取选中的主题。
    pub fn selected_theme(&self) -> Option<&ThemeInfo> {
        self.themes.get(self.selected)
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => self.choose(),
            _ => {}
        }
    }

    /// 渲染主题选择器。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.theme.selectTitle"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, theme) in self.themes.iter().enumerate() {
            let selected = i == self.selected;
            let pointer = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            let dark_light = if theme.is_dark { "🌙" } else { "☀" };
            rows.push(UiNode::styled_text(
                format!("{pointer}{dark_light} {}", theme.display_name),
                style,
            ));

            if selected && let Some(desc) = &theme.description {
                rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.theme.controls"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_settings() -> Vec<SettingsSection> {
        vec![
            SettingsSection::new(
                "General",
                vec![
                    SettingItem::toggle("dark_mode", "Dark Mode", true),
                    SettingItem::select(
                        "language",
                        "Language",
                        vec!["en".to_string(), "zh".to_string()],
                        0,
                    ),
                    SettingItem::text("model", "Model", "model not selected"),
                ],
            ),
            SettingsSection::new(
                "Advanced",
                vec![
                    SettingItem::number("timeout", "Timeout (s)", 30.0),
                    SettingItem::button("reset", "Reset to defaults")
                        .with_description("Reset all settings to default values"),
                ],
            ),
        ]
    }

    #[test]
    fn setting_item_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let item = SettingItem::toggle("key", "Label", true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&item.render_for_locale(false, Locale::En));
        assert!(output.contains("[ON]"));
    }

    #[test]
    fn setting_item_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let item = SettingItem::select("key", "Lang", vec!["en".to_string(), "zh".to_string()], 1);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&item.render_for_locale(false, Locale::En));
        assert!(output.contains("zh"));
    }

    #[test]
    fn setting_item_disabled() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let item = SettingItem::toggle("key", "Label", true).disabled();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&item.render_for_locale(false, Locale::En));
        assert!(output.contains("Label"));
    }

    #[test]
    fn settings_page_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SettingsPageState::new(sample_settings()).unwrap();
        assert_eq!(state.selected_section, 0);
        assert_eq!(state.selected_item, 0);
        state.move_down();
        assert_eq!(state.selected_item, 1);
        state.move_down();
        assert_eq!(state.selected_item, 2);
        state.move_down(); // moves to next section
        assert_eq!(state.selected_section, 1);
        assert_eq!(state.selected_item, 0);
    }

    #[test]
    fn settings_page_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SettingsPageState::new(sample_settings()).unwrap();
        state.toggle_current();
        // 切换应该已经翻转
        if let SettingItemType::Toggle(on) = &state.sections[0].items[0].value_type {
            assert!(!on); // was true, now false
        }
    }

    #[test]
    fn settings_page_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = SettingsPageState::new(sample_settings()).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Settings"));
        assert!(output.contains("General"));
        assert!(output.contains("Advanced"));
        assert!(output.contains("Dark Mode"));
    }

    #[test]
    fn settings_page_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SettingsPageState::new(sample_settings()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn settings_page_rejects_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(SettingsPageState::new(vec![]).is_err());
    }

    #[test]
    fn settings_simple_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let node = settings_screen_simple("model not selected", "zh", "Dark");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("model: model not selected"));
        assert!(!output.contains("poem-mock"));
        assert!(output.contains("theme: Dark"));
    }

    // ── Model Picker Tests ──

    fn sample_models() -> Vec<ModelInfo> {
        vec![
            ModelInfo::new("claude-opus-4-6", "Claude Opus 4.6")
                .with_description("Most capable model")
                .with_max_tokens(200000),
            ModelInfo::new("claude-sonnet-4-6", "Claude Sonnet 4.6")
                .with_description("Fast and capable")
                .with_max_tokens(200000),
            ModelInfo::new("claude-haiku-4-5", "Claude Haiku 4.5")
                .with_description("Fastest model")
                .with_max_tokens(200000),
            ModelInfo::new("gpt-4o", "GPT-4o").unavailable(),
        ]
    }

    #[test]
    fn model_picker_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_down();
        assert_eq!(state.selected, 3);
        state.move_down(); // wraps to 0
        assert_eq!(state.selected, 0);
        state.move_up(); // wraps to last
        assert_eq!(state.selected, 3);
    }

    #[test]
    fn model_picker_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.input_char('h');
        let filtered = state.filtered_models();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1.id, "claude-haiku-4-5");
    }

    #[test]
    fn model_picker_backspace() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.input_char('h');
        assert_eq!(state.filtered_models().len(), 1);
        state.backspace();
        assert_eq!(state.filtered_models().len(), 4);
    }

    #[test]
    fn model_picker_choose_available() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.choose();
        assert!(state.chosen);
        assert_eq!(state.selected_model().unwrap().id, "claude-opus-4-6");
    }

    #[test]
    fn model_picker_reject_unavailable() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.selected = 3; // gpt-4o, unavailable
        state.choose();
        assert!(!state.chosen);
    }

    #[test]
    fn model_picker_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn model_picker_key_input() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ModelPickerState::new(sample_models()).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.selected, 1);
        state.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(state.selected, 0);
        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(state.chosen);
    }

    #[test]
    fn model_picker_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ModelPickerState::new(sample_models()).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Select Model"));
        assert!(output.contains("Claude Opus 4.6"));
        assert!(output.contains("Claude Sonnet 4.6"));
    }

    #[test]
    fn model_picker_empty_rejected() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(ModelPickerState::new(vec![]).is_err());
    }

    // ── Theme Picker Tests ──

    fn sample_themes() -> Vec<ThemeInfo> {
        vec![
            ThemeInfo::new("dark", "Dark", true).with_description("Dark theme for night use"),
            ThemeInfo::new("light", "Light", false).with_description("Light theme for day use"),
            ThemeInfo::new("monokai", "Monokai", true),
        ]
    }

    #[test]
    fn theme_picker_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ThemePickerState::new(sample_themes(), "dark").unwrap();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_down(); // stays at end
        assert_eq!(state.selected, 2);
        state.move_up();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
        state.move_up(); // stays at start
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn theme_picker_select_current() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ThemePickerState::new(sample_themes(), "monokai").unwrap();
        assert_eq!(state.selected, 2);
        assert_eq!(state.selected_theme().unwrap().id, "monokai");
    }

    #[test]
    fn theme_picker_choose() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ThemePickerState::new(sample_themes(), "dark").unwrap();
        state.choose();
        assert!(state.chosen);
    }

    #[test]
    fn theme_picker_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ThemePickerState::new(sample_themes(), "dark").unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn theme_picker_key_input() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ThemePickerState::new(sample_themes(), "dark").unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.selected, 1);
        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(state.chosen);
        assert_eq!(state.selected_theme().unwrap().id, "light");
    }

    #[test]
    fn theme_picker_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ThemePickerState::new(sample_themes(), "dark").unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Select Theme"));
        assert!(output.contains("Dark"));
        assert!(output.contains("Light"));
        assert!(output.contains("Monokai"));
    }

    #[test]
    fn theme_picker_empty_rejected() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(ThemePickerState::new(vec![], "dark").is_err());
    }
}
