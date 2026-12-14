//! 引出对话框组件。
//!
//! 提供用户引出对话框、问题视图和反馈调查。

use crate::{TextStyle, TuiColor, UiNode};

/// 旧版 schema form 字段异步解析 spinner 帧。
const RESOLVING_SPINNER_CHARS: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// 引出类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElicitationType {
    /// 文本输入。
    Text,
    /// 确认。
    Confirm,
    /// 选择。
    Select,
    /// 多选。
    MultiSelect,
}

/// 引出表单字段类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElicitationFormFieldType {
    /// 文本字段。
    Text,
    /// 数字字段。
    Number,
    /// 整数字段。
    Integer,
    /// 布尔字段。
    Boolean,
    /// 单选枚举字段。
    Select,
    /// 多选枚举字段。
    MultiSelect,
}

/// schema form 按钮焦点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElicitationFormButton {
    /// 接受并提交表单。
    Accept,
    /// 拒绝当前请求。
    Decline,
}

/// 引出表单字段状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationFormField {
    /// 字段名称，用于提交 JSON object。
    pub name: String,
    /// 展示标签。
    pub label: String,
    /// 字段描述。
    pub description: String,
    /// 字段类型。
    pub field_type: ElicitationFormFieldType,
    /// 枚举选项。
    pub options: Vec<String>,
    /// 枚举提交值；为空时使用 options。
    pub option_values: Vec<String>,
    /// 多选/布尔选中状态。
    pub selected: Vec<bool>,
    /// 多选枚举中不在当前 schema 选项内、但旧版 formValues 会保留的值。
    pub extra_values: Vec<String>,
    /// 当前选项光标。
    pub option_cursor: usize,
    /// 枚举/多选 accordion 是否展开。
    pub expanded: bool,
    /// 文本输入值。
    pub text_value: String,
    /// 字符串格式约束，例如 date 或 date-time。
    pub format: Option<String>,
    /// 字符串最小长度约束。
    pub min_length: Option<usize>,
    /// 字符串最大长度约束。
    pub max_length: Option<usize>,
    /// 数值最小值约束。
    pub minimum: Option<f64>,
    /// 数值最大值约束。
    pub maximum: Option<f64>,
    /// 多选最少选择项数约束。
    pub min_items: Option<usize>,
    /// 多选最多选择项数约束。
    pub max_items: Option<usize>,
    /// 字段值是否已经由 default 或用户交互设置。
    pub value_set: bool,
    /// 是否必填。
    pub required: bool,
    /// 字段是否正在异步解析。
    pub resolving: bool,
    /// 当前字段校验错误。
    pub validation_error: Option<String>,
}

impl ElicitationFormField {
    /// 创建文本字段。
    pub fn text(name: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            description: String::new(),
            field_type: ElicitationFormFieldType::Text,
            options: Vec::new(),
            option_values: Vec::new(),
            selected: Vec::new(),
            extra_values: Vec::new(),
            option_cursor: 0,
            expanded: false,
            text_value: String::new(),
            format: None,
            min_length: None,
            max_length: None,
            minimum: None,
            maximum: None,
            min_items: None,
            max_items: None,
            value_set: false,
            required: false,
            resolving: false,
            validation_error: None,
        }
    }

    /// 创建数字字段。
    pub fn number(name: impl Into<String>, label: impl Into<String>) -> Self {
        let mut field = Self::text(name, label);
        field.field_type = ElicitationFormFieldType::Number;
        field
    }

    /// 创建整数字段。
    pub fn integer(name: impl Into<String>, label: impl Into<String>) -> Self {
        let mut field = Self::text(name, label);
        field.field_type = ElicitationFormFieldType::Integer;
        field
    }

    /// 创建布尔字段。
    pub fn boolean(name: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            description: String::new(),
            field_type: ElicitationFormFieldType::Boolean,
            options: vec!["true".to_string(), "false".to_string()],
            option_values: Vec::new(),
            selected: vec![false],
            extra_values: Vec::new(),
            option_cursor: 0,
            expanded: false,
            text_value: String::new(),
            format: None,
            min_length: None,
            max_length: None,
            minimum: None,
            maximum: None,
            min_items: None,
            max_items: None,
            value_set: false,
            required: false,
            resolving: false,
            validation_error: None,
        }
    }

    /// 创建单选字段。
    pub fn select(name: impl Into<String>, label: impl Into<String>, options: Vec<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            description: String::new(),
            field_type: ElicitationFormFieldType::Select,
            options,
            option_values: Vec::new(),
            selected: Vec::new(),
            extra_values: Vec::new(),
            option_cursor: 0,
            expanded: false,
            text_value: String::new(),
            format: None,
            min_length: None,
            max_length: None,
            minimum: None,
            maximum: None,
            min_items: None,
            max_items: None,
            value_set: false,
            required: false,
            resolving: false,
            validation_error: None,
        }
    }

    /// 创建多选字段。
    pub fn multi_select(
        name: impl Into<String>,
        label: impl Into<String>,
        options: Vec<String>,
    ) -> Self {
        let selected = vec![false; options.len()];
        Self {
            name: name.into(),
            label: label.into(),
            description: String::new(),
            field_type: ElicitationFormFieldType::MultiSelect,
            options,
            option_values: Vec::new(),
            selected,
            extra_values: Vec::new(),
            option_cursor: 0,
            expanded: false,
            text_value: String::new(),
            format: None,
            min_length: None,
            max_length: None,
            minimum: None,
            maximum: None,
            min_items: None,
            max_items: None,
            value_set: false,
            required: false,
            resolving: false,
            validation_error: None,
        }
    }
}

/// 引出对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationDialogState {
    /// 标题。
    pub title: String,
    /// 描述。
    pub description: String,
    /// 引出类型。
    pub elicitation_type: ElicitationType,
    /// 选项（用于 Select/MultiSelect）。
    pub options: Vec<String>,
    /// 选中状态（用于 MultiSelect）。
    pub selected: Vec<bool>,
    /// 当前光标。
    pub cursor: usize,
    /// 文本输入值。
    pub text_value: String,
    /// 表单字段；非空时按 schema form 渲染和交互。
    pub form_fields: Vec<ElicitationFormField>,
    /// schema form 当前聚焦按钮；为 None 时聚焦字段。
    pub form_focused_button: Option<ElicitationFormButton>,
    /// schema form 最多展示字段数；为 None 时不裁剪。
    pub form_max_visible_fields: Option<usize>,
    /// schema form resolving spinner 当前帧。
    pub form_resolving_spinner_frame: usize,
    /// 是否打开。
    pub open: bool,
}

impl ElicitationDialogState {
    /// 创建。
    pub fn new(title: impl Into<String>, elicitation_type: ElicitationType) -> Self {
        Self {
            title: title.into(),
            description: String::new(),
            elicitation_type,
            options: Vec::new(),
            selected: Vec::new(),
            cursor: 0,
            text_value: String::new(),
            form_fields: Vec::new(),
            form_focused_button: None,
            form_max_visible_fields: None,
            form_resolving_spinner_frame: 0,
            open: false,
        }
    }

    /// 推进 schema form resolving spinner 帧。
    pub fn tick_resolving_spinner(&mut self) {
        self.form_resolving_spinner_frame = self.form_resolving_spinner_frame.wrapping_add(1);
    }

    /// 渲染 OpenCode 风格的请求 dock。
    pub fn render_opencode_dock(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }
        use crate::theme_opencode as oc;
        let mut rows = vec![UiNode::styled_text(
            format!("{} {}", oc::BORDER_LEFT, self.title),
            TextStyle::color(oc::primary()),
        )];
        if !self.description.is_empty() {
            rows.push(UiNode::styled_text(
                format!("  {}", self.description),
                TextStyle::color(oc::text_muted()),
            ));
        }
        rows.push(UiNode::EmptyLine);
        match self.elicitation_type {
            ElicitationType::Text => rows.push(UiNode::styled_text(
                format!(
                    "  {}",
                    if self.text_value.is_empty() {
                        poem_i18n::t("tui.label.9ffeb4317918")
                    } else {
                        self.text_value.clone()
                    }
                ),
                TextStyle::color(if self.text_value.is_empty() {
                    oc::text_muted()
                } else {
                    oc::text()
                }),
            )),
            ElicitationType::Confirm | ElicitationType::Select | ElicitationType::MultiSelect => {
                let options: Vec<String> = if self.elicitation_type == ElicitationType::Confirm {
                    vec![poem_i18n::t("core.ask.yes"), poem_i18n::t("core.ask.no")]
                } else {
                    self.options.clone()
                };
                for (i, label) in options.iter().enumerate() {
                    let picked = self.selected.get(i).copied().unwrap_or(false);
                    let active = i == self.cursor;
                    let marker = if self.elicitation_type == ElicitationType::MultiSelect {
                        format!("[{}]", if picked { "✓" } else { " " })
                    } else {
                        format!("{}.", i + 1)
                    };
                    let style = if active {
                        TextStyle::color_with_background(oc::secondary(), oc::background_element())
                    } else if picked {
                        TextStyle::color(oc::success())
                    } else {
                        TextStyle::color(oc::text())
                    };
                    rows.push(UiNode::row(vec![
                        UiNode::styled_text(
                            format!("  {marker} "),
                            TextStyle::color(oc::text_muted()),
                        ),
                        UiNode::styled_text(label.clone(), style),
                    ]));
                }
            }
        }
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.f0e2ef05e7ea"),
            TextStyle::color(oc::text_muted()),
        ));
        UiNode::column(rows)
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(&self.title, TextStyle::bold()));

        if !self.description.is_empty() {
            rows.push(UiNode::styled_text(&self.description, TextStyle::default()));
        }
        rows.push(UiNode::EmptyLine);

        if !self.form_fields.is_empty() {
            self.render_form_fields(&mut rows);
        } else {
            match self.elicitation_type {
                ElicitationType::Text => {
                    rows.push(UiNode::styled_text(
                        if self.text_value.is_empty() {
                            poem_i18n::t("tui.label.898e64f6e879")
                        } else {
                            self.text_value.clone()
                        },
                        if self.text_value.is_empty() {
                            TextStyle::dim()
                        } else {
                            TextStyle::default()
                        },
                    ));
                }
                ElicitationType::Confirm => {
                    let options = [poem_i18n::t("core.ask.yes"), poem_i18n::t("core.ask.no")];
                    for (i, opt) in options.iter().enumerate() {
                        let selected = i == self.cursor;
                        let prefix = if selected { "> " } else { "  " };
                        let style = if selected {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        };
                        rows.push(UiNode::row(vec![
                            UiNode::styled_text(prefix, style.clone()),
                            UiNode::styled_text(opt.clone(), style),
                        ]));
                    }
                }
                ElicitationType::Select => {
                    for (i, opt) in self.options.iter().enumerate() {
                        let selected = i == self.cursor;
                        let prefix = if selected { "> " } else { "  " };
                        let style = if selected {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        };
                        rows.push(UiNode::row(vec![
                            UiNode::styled_text(prefix, style.clone()),
                            UiNode::styled_text(opt, style),
                        ]));
                    }
                }
                ElicitationType::MultiSelect => {
                    for (i, opt) in self.options.iter().enumerate() {
                        let selected = i == self.cursor;
                        let checked = self.selected.get(i).copied().unwrap_or(false);
                        let prefix = if selected { "> " } else { "  " };
                        let checkbox = if checked { "[x]" } else { "[ ]" };
                        let style = if selected {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        };
                        rows.push(UiNode::row(vec![
                            UiNode::styled_text(prefix, style.clone()),
                            UiNode::styled_text(
                                checkbox,
                                if checked {
                                    TextStyle::color(TuiColor::Success)
                                } else {
                                    TextStyle::dim()
                                },
                            ),
                            UiNode::styled_text(" ", TextStyle::default()),
                            UiNode::styled_text(opt, style),
                        ]));
                    }
                }
            }
        }

        UiNode::column(rows)
    }

    /// 渲染 schema form 字段。
    fn render_form_fields(&self, rows: &mut Vec<UiNode>) {
        let window = self.form_field_window();
        if window.start > 0 {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.58c4cb542067",
                    &[("p0", &format!("{}", window.start))],
                ),
                TextStyle::dim(),
            ));
        }
        for (index, field) in self
            .form_fields
            .iter()
            .enumerate()
            .skip(window.start)
            .take(window.end.saturating_sub(window.start))
        {
            let active = self.form_focused_button.is_none() && index == self.cursor;
            let pointer = if active { "> " } else { "  " };
            let label_style = if active {
                TextStyle::color(field_selection_color(field))
            } else {
                TextStyle::default()
            };
            let required = if field.required { " *" } else { "" };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(pointer, label_style.clone()),
                field_status_node(field, self.form_resolving_spinner_frame),
                UiNode::styled_text(" ", TextStyle::default()),
                UiNode::styled_text(format!("{}{}: ", field.label, required), label_style),
                UiNode::styled_text(field_display_value(field, active), TextStyle::default()),
            ]));
            if active && field.expanded {
                render_field_accordion(field, rows);
            }
            if active && !field.description.is_empty() {
                rows.push(UiNode::styled_text(
                    format!("    {}", field.description),
                    TextStyle::dim(),
                ));
            }
            if let Some(error) = &field.validation_error {
                rows.push(UiNode::styled_text(
                    format!("    {}", error),
                    TextStyle::color(TuiColor::Error),
                ));
            }
        }
        if window.end < self.form_fields.len() {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.f9cd3a08041f",
                    &[("p0", &format!("{}", self.form_fields.len() - window.end))],
                ),
                TextStyle::dim(),
            ));
        }
        rows.push(UiNode::EmptyLine);
        self.render_form_buttons(rows);
        rows.push(UiNode::styled_text(
            self.form_shortcut_hint(),
            TextStyle::dim(),
        ));
    }

    /// 渲染 schema form 底部快捷键提示，按旧版 inputGuide 随当前字段动态变化。
    fn form_shortcut_hint(&self) -> String {
        let Some(field) = self
            .form_focused_button
            .is_none()
            .then(|| self.form_fields.get(self.cursor))
            .flatten()
        else {
            return "Esc Cancel  ↑↓ Navigate".to_string();
        };

        let mut hints = vec![
            "Esc Cancel".to_string(),
            "↑↓ Navigate".to_string(),
            "Backspace Unset".to_string(),
        ];
        match field.field_type {
            ElicitationFormFieldType::Boolean => {
                hints.push("Space Toggle".to_string());
            }
            ElicitationFormFieldType::Select => {
                hints.push(if field.expanded {
                    "Space Select".to_string()
                } else {
                    "→ Expand".to_string()
                });
            }
            ElicitationFormFieldType::MultiSelect => {
                hints.push(if field.expanded {
                    "Space Toggle".to_string()
                } else {
                    "→ Expand".to_string()
                });
            }
            ElicitationFormFieldType::Text
            | ElicitationFormFieldType::Number
            | ElicitationFormFieldType::Integer => {}
        }
        hints.join("  ")
    }

    /// 计算 schema form 字段可见窗口，复刻旧版按焦点居中的窗口算法。
    fn form_field_window(&self) -> FormFieldWindow {
        let total = self.form_fields.len();
        let Some(max_visible) = self.form_max_visible_fields else {
            return FormFieldWindow {
                start: 0,
                end: total,
            };
        };
        let max_visible = max_visible.max(2);
        if total <= max_visible {
            return FormFieldWindow {
                start: 0,
                end: total,
            };
        }
        let focus_index = if self.form_focused_button.is_some() {
            total.saturating_sub(1)
        } else {
            self.cursor.min(total.saturating_sub(1))
        };
        let mut start = focus_index.saturating_sub(max_visible / 2);
        let end = (start + max_visible).min(total);
        start = end.saturating_sub(max_visible);
        FormFieldWindow { start, end }
    }

    /// 渲染 schema form 按钮行。
    fn render_form_buttons(&self, rows: &mut Vec<UiNode>) {
        let accept_focused = self.form_focused_button == Some(ElicitationFormButton::Accept);
        let decline_focused = self.form_focused_button == Some(ElicitationFormButton::Decline);
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                if accept_focused { "> " } else { "  " },
                if accept_focused {
                    TextStyle::color(TuiColor::Success)
                } else {
                    TextStyle::dim()
                },
            ),
            UiNode::styled_text(
                poem_i18n::t("tui.text.a7599f826a58"),
                if accept_focused {
                    TextStyle::color(TuiColor::Success)
                } else {
                    TextStyle::dim()
                },
            ),
            UiNode::styled_text(
                if decline_focused { "> " } else { "  " },
                if decline_focused {
                    TextStyle::color(TuiColor::Error)
                } else {
                    TextStyle::dim()
                },
            ),
            UiNode::styled_text(
                poem_i18n::t("tui.text.6c30a2630df3"),
                if decline_focused {
                    TextStyle::color(TuiColor::Error)
                } else {
                    TextStyle::dim()
                },
            ),
        ]));
    }
}

/// schema form 字段可见窗口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FormFieldWindow {
    /// 起始字段索引。
    start: usize,
    /// 结束字段索引，不包含该位置。
    end: usize,
}

/// 返回 schema form 字段状态标记节点。
fn field_status_node(field: &ElicitationFormField, spinner_frame: usize) -> UiNode {
    let (marker, style) = if field.resolving {
        (
            RESOLVING_SPINNER_CHARS[spinner_frame % RESOLVING_SPINNER_CHARS.len()].to_string(),
            TextStyle::color(TuiColor::Warning),
        )
    } else if field.validation_error.is_some() {
        ("⚠".to_string(), TextStyle::color(TuiColor::Error))
    } else if field_has_value(field) {
        ("✓".to_string(), TextStyle::color(TuiColor::Success))
    } else if field.required {
        ("*".to_string(), TextStyle::color(TuiColor::Error))
    } else {
        (" ".to_string(), TextStyle::default())
    };
    UiNode::styled_text(marker, style)
}

/// 返回字段 active 颜色，复刻旧版 selectionColor。
fn field_selection_color(field: &ElicitationFormField) -> TuiColor {
    if field.validation_error.is_some() {
        TuiColor::Error
    } else if field_has_value(field) {
        TuiColor::Success
    } else if field.required {
        TuiColor::Error
    } else {
        TuiColor::Suggestion
    }
}

/// 判断字段是否有可提交值。
fn field_has_value(field: &ElicitationFormField) -> bool {
    match field.field_type {
        ElicitationFormFieldType::MultiSelect => {
            field.value_set
                && (field.selected.iter().any(|selected| *selected)
                    || !field.extra_values.is_empty())
        }
        _ => field.value_set,
    }
}

/// 返回字段展示值。
fn field_display_value(field: &ElicitationFormField, active: bool) -> String {
    match field.field_type {
        ElicitationFormFieldType::Text
        | ElicitationFormFieldType::Number
        | ElicitationFormFieldType::Integer => {
            if field.text_value.is_empty() {
                if active {
                    "Type something…".to_string()
                } else if field.value_set {
                    String::new()
                } else {
                    "not set".to_string()
                }
            } else if matches!(field.format.as_deref(), Some("date" | "date-time")) {
                format_date_display(&field.text_value, field.format.as_deref())
            } else {
                field.text_value.clone()
            }
        }
        ElicitationFormFieldType::Boolean => {
            if !field.value_set {
                if active {
                    "[ ]".to_string()
                } else {
                    "not set".to_string()
                }
            } else if field.selected.first().copied().unwrap_or(false) {
                "[x]".to_string()
            } else {
                "[ ]".to_string()
            }
        }
        ElicitationFormFieldType::Select => {
            if active && field.expanded {
                return "▾".to_string();
            }
            let arrow = if active { "▸ " } else { "" };
            if field.value_set && !field.text_value.is_empty() {
                format!("{}{}", arrow, field.text_value)
            } else if field.value_set {
                format!(
                    "{}{}",
                    arrow,
                    field
                        .options
                        .get(field.option_cursor)
                        .cloned()
                        .unwrap_or_else(|| "(none)".to_string())
                )
            } else {
                poem_i18n::t_with_params("tui.text.4028b281bd1a", &[("p0", &format!("{arrow}"))])
            }
        }
        ElicitationFormFieldType::MultiSelect => {
            if active && field.expanded {
                return "▾".to_string();
            }
            let arrow = if active { "▸ " } else { "" };
            let selected = field
                .options
                .iter()
                .zip(field.selected.iter())
                .filter(|&(_option, selected)| *selected)
                .map(|(option, _selected)| option.clone())
                .collect::<Vec<_>>();
            let selected = selected
                .into_iter()
                .chain(field.extra_values.iter().cloned())
                .collect::<Vec<_>>();
            if selected.is_empty() {
                poem_i18n::t_with_params("tui.text.4028b281bd1a", &[("p0", &format!("{arrow}"))])
            } else {
                format!("{}{}", arrow, selected.join(", "))
            }
        }
    }
}

/// 按旧版 schema form 规则格式化 ISO date/date-time 展示值。
///
/// 提交时仍保留字段里的 ISO 字符串；这里仅影响 TUI 中非编辑态的可读展示。
fn format_date_display(value: &str, format: Option<&str>) -> String {
    match format {
        Some("date") => format_date_only_display(value).unwrap_or_else(|| value.to_string()),
        Some("date-time") => format_date_time_display(value).unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}

/// 格式化 date-only 字符串，避免时区位移。
fn format_date_only_display(value: &str) -> Option<String> {
    let date = parse_iso_date(value)?;
    let weekday = weekday_name(date_weekday(date.0, date.1, date.2)?);
    let month = month_name(date.1)?;
    Some(format!("{weekday}, {month} {}, {}", date.2, date.0))
}

/// 格式化 RFC3339 date-time 字符串为旧版 en-US 风格。
fn format_date_time_display(value: &str) -> Option<String> {
    let date_time = parse_rfc3339_parts(value)?;
    let weekday = weekday_name(date_weekday(
        date_time.year,
        date_time.month,
        date_time.day,
    )?);
    let month = month_name(date_time.month)?;
    let hour12 = match date_time.hour % 12 {
        0 => 12,
        hour => hour,
    };
    let meridiem = if date_time.hour < 12 { "AM" } else { "PM" };
    Some(format!(
        "{weekday}, {month} {}, {}, {hour12}:{:02} {meridiem} GMT{}",
        date_time.day, date_time.year, date_time.minute, date_time.offset
    ))
}

/// 已解析的 RFC3339 片段。
#[derive(Debug, Clone, PartialEq, Eq)]
struct DateTimeDisplayParts {
    /// 年份。
    year: i32,
    /// 月份。
    month: u32,
    /// 日期。
    day: u32,
    /// 小时。
    hour: u32,
    /// 分钟。
    minute: u32,
    /// 时区偏移展示文本。
    offset: String,
}

/// 解析 `YYYY-MM-DD`。
fn parse_iso_date(value: &str) -> Option<(i32, u32, u32)> {
    let mut parts = value.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || !is_valid_date(year, month, day) {
        return None;
    }
    Some((year, month, day))
}

/// 解析当前 UI 需要的 RFC3339 基本片段。
fn parse_rfc3339_parts(value: &str) -> Option<DateTimeDisplayParts> {
    let (date, time_with_zone) = value.split_once('T')?;
    let (year, month, day) = parse_iso_date(date)?;
    let (time, offset) = split_time_and_offset(time_with_zone)?;
    let mut parts = time.split(':');
    let hour = parts.next()?.parse::<u32>().ok()?;
    let minute = parts.next()?.parse::<u32>().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(DateTimeDisplayParts {
        year,
        month,
        day,
        hour,
        minute,
        offset,
    })
}

/// 拆分 RFC3339 的时间和时区部分。
fn split_time_and_offset(value: &str) -> Option<(&str, String)> {
    if let Some(time) = value.strip_suffix('Z') {
        return Some((time, "+00:00".to_string()));
    }
    let offset_index = value
        .char_indices()
        .skip(1)
        .find_map(|(index, ch)| matches!(ch, '+' | '-').then_some(index))?;
    let (time, offset) = value.split_at(offset_index);
    Some((time, offset.to_string()))
}

/// 判断日期是否有效。
fn is_valid_date(year: i32, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) {
        return false;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

/// 判断闰年。
fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 返回公历日期的星期索引，0=Sunday。
fn date_weekday(year: i32, month: u32, day: u32) -> Option<u32> {
    if !is_valid_date(year, month, day) {
        return None;
    }
    let (year, month) = if month < 3 {
        (year - 1, month + 12)
    } else {
        (year, month)
    };
    let k = year % 100;
    let j = year / 100;
    let h = (day as i32 + ((13 * (month as i32 + 1)) / 5) + k + (k / 4) + (j / 4) + (5 * j))
        .rem_euclid(7);
    Some(((h + 6) % 7) as u32)
}

/// 返回英文星期短名。
fn weekday_name(index: u32) -> &'static str {
    match index {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        6 => "Sat",
        _ => "",
    }
}

/// 返回英文月份短名。
fn month_name(month: u32) -> Option<&'static str> {
    match month {
        1 => Some("Jan"),
        2 => Some("Feb"),
        3 => Some("Mar"),
        4 => Some("Apr"),
        5 => Some("May"),
        6 => Some("Jun"),
        7 => Some("Jul"),
        8 => Some("Aug"),
        9 => Some("Sep"),
        10 => Some("Oct"),
        11 => Some("Nov"),
        12 => Some("Dec"),
        _ => None,
    }
}

/// 渲染 enum/multi-select 展开选项。
fn render_field_accordion(field: &ElicitationFormField, rows: &mut Vec<UiNode>) {
    match field.field_type {
        ElicitationFormFieldType::Select => {
            for (index, option) in field.options.iter().enumerate() {
                let focused = index == field.option_cursor;
                let checked = field.value_set && focused;
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(
                        if focused { "      > " } else { "        " },
                        if focused {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        },
                    ),
                    UiNode::styled_text(
                        if checked { "(o) " } else { "( ) " },
                        if checked {
                            TextStyle::color(TuiColor::Success)
                        } else {
                            TextStyle::dim()
                        },
                    ),
                    UiNode::styled_text(
                        option,
                        if focused {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        },
                    ),
                ]));
            }
        }
        ElicitationFormFieldType::MultiSelect => {
            for (index, option) in field.options.iter().enumerate() {
                let focused = index == field.option_cursor;
                let checked = field.selected.get(index).copied().unwrap_or(false);
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(
                        if focused { "      > " } else { "        " },
                        if focused {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        },
                    ),
                    UiNode::styled_text(
                        if checked { "[x] " } else { "[ ] " },
                        if checked {
                            TextStyle::color(TuiColor::Success)
                        } else {
                            TextStyle::dim()
                        },
                    ),
                    UiNode::styled_text(
                        option,
                        if focused {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        },
                    ),
                ]));
            }
        }
        ElicitationFormFieldType::Text
        | ElicitationFormFieldType::Number
        | ElicitationFormFieldType::Integer
        | ElicitationFormFieldType::Boolean => {}
    }
}

/// 问题视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionViewState {
    /// 问题文本。
    pub question: String,
    /// 选项。
    pub options: Vec<QuestionOption>,
    /// 当前光标。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

/// 问题选项。
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionOption {
    /// 标签。
    pub label: String,
    /// 描述。
    pub description: Option<String>,
    /// 是否推荐。
    pub recommended: bool,
}

impl QuestionOption {
    /// 创建。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: None,
            recommended: false,
        }
    }
}

impl QuestionViewState {
    /// 创建。
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            options: Vec::new(),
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
        rows.push(UiNode::styled_text(&self.question, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        for (i, opt) in self.options.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            let mut parts = vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&opt.label, style),
            ];
            if opt.recommended {
                parts.push(UiNode::styled_text(
                    poem_i18n::t("tui.text.9405d55283cd"),
                    TextStyle::color(TuiColor::Success),
                ));
            }
            rows.push(UiNode::row(parts));

            if let Some(ref desc) = opt.description {
                rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
            }
        }

        UiNode::column(rows)
    }
}

/// 文件权限对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct FilePermissionDialogState {
    /// 文件路径。
    pub file_path: String,
    /// 操作类型（read/write/edit）。
    pub operation: String,
    /// 是否允许。
    pub allow: bool,
    /// 是否记住选择。
    pub remember: bool,
    /// 是否打开。
    pub open: bool,
    /// 光标（0=允许，1=拒绝，2=记住）。
    pub cursor: usize,
}

impl FilePermissionDialogState {
    /// 创建。
    pub fn new(file_path: impl Into<String>, operation: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            operation: operation.into(),
            allow: true,
            remember: false,
            open: false,
            cursor: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        UiNode::column(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.d60fea8059ee"), TextStyle::bold()),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("ui.text.c19eeeca947a"), TextStyle::dim()),
                UiNode::styled_text(&self.operation, TextStyle::default()),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.35a13f8518db"), TextStyle::dim()),
                UiNode::styled_text(&self.file_path, TextStyle::default()),
            ]),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 0 { "> " } else { "  " },
                    if self.cursor == 0 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    poem_i18n::t("tui.permission.decision.allow"),
                    TextStyle::color(TuiColor::Success),
                ),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 1 { "> " } else { "  " },
                    if self.cursor == 1 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    poem_i18n::t("tui.permission.decision.deny"),
                    TextStyle::color(TuiColor::Error),
                ),
            ]),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 2 { "> " } else { "  " },
                    if self.cursor == 2 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    if self.remember {
                        poem_i18n::t("tui.label.818e6cb854b8")
                    } else {
                        poem_i18n::t("tui.label.423cf530c089")
                    },
                    if self.remember {
                        TextStyle::color(TuiColor::Success)
                    } else {
                        TextStyle::dim()
                    },
                ),
            ]),
        ])
    }
}

/// 信任对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct TrustDialogState {
    /// 项目路径。
    pub project_path: String,
    /// 是否打开。
    pub open: bool,
    /// 光标（0=信任，1=不信任）。
    pub cursor: usize,
}

impl TrustDialogState {
    /// 创建。
    pub fn new(project_path: impl Into<String>) -> Self {
        Self {
            project_path: project_path.into(),
            open: false,
            cursor: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        UiNode::column(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.c2fb233b23b2"), TextStyle::bold()),
            UiNode::EmptyLine,
            UiNode::styled_text(format!("Path: {}", self.project_path), TextStyle::default()),
            UiNode::EmptyLine,
            UiNode::styled_text(poem_i18n::t("tui.text.ab7a585e6ded"), TextStyle::dim()),
            UiNode::styled_text(poem_i18n::t("tui.text.2e2525f55da7"), TextStyle::dim()),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 0 { "> " } else { "  " },
                    if self.cursor == 0 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    poem_i18n::t("tui.text.db4ecf9d66b1"),
                    TextStyle::color(TuiColor::Success),
                ),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 1 { "> " } else { "  " },
                    if self.cursor == 1 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    poem_i18n::t("tui.text.e987257922a5"),
                    TextStyle::color(TuiColor::Warning),
                ),
            ]),
        ])
    }
}

/// Explicit confirmation for development channel servers/plugins.
#[derive(Debug, Clone, PartialEq)]
pub struct DevelopmentChannelsDialogState {
    pub entries: Vec<String>,
    pub open: bool,
    /// 0 accepts this session; 1 rejects the entries.
    pub cursor: usize,
}

impl DevelopmentChannelsDialogState {
    pub fn new(entries: Vec<String>) -> Self {
        Self {
            entries,
            open: true,
            cursor: 1,
        }
    }

    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }
        let mut rows = vec![
            UiNode::styled_text(poem_i18n::t("tui.text.ad6591dd9051"), TextStyle::bold()),
            UiNode::EmptyLine,
            UiNode::styled_text(
                poem_i18n::t("tui.text.8ab43a5de933"),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(poem_i18n::t("tui.text.d0a2fba0e552"), TextStyle::dim()),
            UiNode::EmptyLine,
        ];
        rows.extend(
            self.entries
                .iter()
                .map(|entry| UiNode::styled_text(format!("  {entry}"), TextStyle::default())),
        );
        rows.extend([
            UiNode::EmptyLine,
            UiNode::styled_text(
                if self.cursor == 0 {
                    format!("> {}", poem_i18n::t("tui.label.087b57a6a8e7").trim())
                } else {
                    poem_i18n::t("tui.label.087b57a6a8e7")
                },
                if self.cursor == 0 {
                    TextStyle::color(TuiColor::Warning)
                } else {
                    TextStyle::default()
                },
            ),
            UiNode::styled_text(
                if self.cursor == 1 {
                    "> Cancel"
                } else {
                    "  Cancel"
                },
                if self.cursor == 1 {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                },
            ),
        ]);
        UiNode::column(rows)
    }
}

/// 技能菜单状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SkillsMenuState {
    /// 技能列表。
    pub skills: Vec<SkillEntry>,
    /// 当前光标。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

/// 技能条目。
#[derive(Debug, Clone, PartialEq)]
pub struct SkillEntry {
    /// 名称。
    pub name: String,
    /// 描述。
    pub description: Option<String>,
    /// 来源（builtin/mcp/user）。
    pub source: String,
    /// 是否启用。
    pub enabled: bool,
}

impl SkillEntry {
    /// 创建。
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            source: source.into(),
            enabled: true,
        }
    }
}

impl SkillsMenuState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            skills: Vec::new(),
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
            poem_i18n::t("plugins.store.nav.skill"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.skills.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.e91f89fdb725"),
                TextStyle::dim(),
            ));
        } else {
            for (i, skill) in self.skills.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let status = if skill.enabled { "●" } else { "○" };
                let status_color = if skill.enabled {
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
                    UiNode::styled_text(&skill.name, style),
                    UiNode::styled_text(format!(" [{}]", skill.source), TextStyle::dim()),
                ]));

                if let Some(ref desc) = skill.description {
                    rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
                }
            }
        }

        UiNode::column(rows)
    }
}

impl Default for SkillsMenuState {
    fn default() -> Self {
        Self::new()
    }
}

/// 反馈调查状态。
#[derive(Debug, Clone, PartialEq)]
pub struct FeedbackSurveyState {
    /// 调查问题。
    pub question: String,
    /// 评分（1-5）。
    pub rating: Option<u8>,
    /// 评论。
    pub comment: String,
    /// 是否打开。
    pub open: bool,
    /// 是否已提交。
    pub submitted: bool,
}

impl FeedbackSurveyState {
    /// 创建。
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            rating: None,
            comment: String::new(),
            open: false,
            submitted: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        if self.submitted {
            return UiNode::styled_text(
                poem_i18n::t("tui.text.d208e176d887"),
                TextStyle::color(TuiColor::Success),
            );
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(&self.question, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        let rating_display: Vec<UiNode> = (1..=5)
            .map(|r| {
                let selected = self.rating == Some(r);
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::dim()
                };
                UiNode::styled_text(format!("[{r}] "), style)
            })
            .collect();
        rows.push(UiNode::row(rating_display));

        if !self.comment.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(&self.comment, TextStyle::default()));
        }

        UiNode::column(rows)
    }
}

/// 远程会话对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteSessionDialogState {
    /// 会话名称。
    pub session_name: String,
    /// 连接状态。
    pub status: RemoteSessionStatus,
    /// 是否打开。
    pub open: bool,
}

/// 远程会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteSessionStatus {
    /// 连接中。
    Connecting,
    /// 已连接。
    Connected,
    /// 断开中。
    Disconnecting,
    /// 已断开。
    Disconnected,
    /// 错误。
    Error,
}

impl RemoteSessionStatus {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            RemoteSessionStatus::Connecting => TuiColor::Suggestion,
            RemoteSessionStatus::Connected => TuiColor::Success,
            RemoteSessionStatus::Disconnecting => TuiColor::Warning,
            RemoteSessionStatus::Disconnected => TuiColor::Dim,
            RemoteSessionStatus::Error => TuiColor::Error,
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            RemoteSessionStatus::Connecting => "Connecting...",
            RemoteSessionStatus::Connected => "Connected",
            RemoteSessionStatus::Disconnecting => "Disconnecting...",
            RemoteSessionStatus::Disconnected => "Disconnected",
            RemoteSessionStatus::Error => "Error",
        }
    }
}

impl RemoteSessionDialogState {
    /// 创建。
    pub fn new(session_name: impl Into<String>) -> Self {
        Self {
            session_name: session_name.into(),
            status: RemoteSessionStatus::Connecting,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        UiNode::column(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.0f3729b34176"), TextStyle::bold()),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.75cccf69c166"), TextStyle::dim()),
                UiNode::styled_text(&self.session_name, TextStyle::default()),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    poem_i18n::t("tui.permission.detail.mcp.status"),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(
                    poem_i18n::t_label(self.status.label()),
                    TextStyle::color(self.status.color()),
                ),
            ]),
        ])
    }
}

/// PR 标记状态。
#[derive(Debug, Clone, PartialEq)]
pub struct PrBadgeState {
    /// PR 编号。
    pub pr_number: usize,
    /// PR 标题。
    pub title: String,
    /// 状态（open/closed/merged）。
    pub status: String,
    /// 是否显示。
    pub visible: bool,
}

impl PrBadgeState {
    /// 创建。
    pub fn new(pr_number: usize, title: impl Into<String>) -> Self {
        Self {
            pr_number,
            title: title.into(),
            status: "open".to_string(),
            visible: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible {
            return UiNode::EmptyLine;
        }

        let status_color = match self.status.as_str() {
            "open" => TuiColor::Success,
            "closed" => TuiColor::Error,
            "merged" => TuiColor::AnsiMagenta,
            _ => TuiColor::Dim,
        };

        UiNode::row(vec![
            UiNode::styled_text(
                format!("#{}", self.pr_number),
                TextStyle::color(status_color),
            ),
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(&self.title, TextStyle::default()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elicitation_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Choose one", ElicitationType::Select);
        state.options.push("Option A".to_string());
        state.options.push("Option B".to_string());
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Option A"));
    }

    #[test]
    fn elicitation_dialog_renders_schema_form_fields() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut name = ElicitationFormField::text("name", "Name");
        name.text_value = "Ada".to_string();
        name.value_set = true;
        name.required = true;
        let mut enabled = ElicitationFormField::boolean("enabled", "Enabled");
        enabled.selected = vec![true];
        enabled.value_set = true;
        let mut role = ElicitationFormField::select(
            "role",
            "Role",
            vec!["admin".to_string(), "viewer".to_string()],
        );
        role.value_set = true;
        state.form_fields = vec![name, enabled, role];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Name *"));
        assert!(output.contains("Ada"));
        assert!(output.contains("Enabled"));
        assert!(output.contains("[x]"));
        assert!(output.contains("Role"));
        assert!(output.contains("admin"));
    }

    #[test]
    fn elicitation_dialog_renders_schema_form_boolean_as_checkbox() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Flags", ElicitationType::Text);
        let active_unset = ElicitationFormField::boolean("active", "Active");
        let mut inactive_unset = ElicitationFormField::boolean("inactive", "Inactive");
        inactive_unset.required = false;
        let mut disabled = ElicitationFormField::boolean("disabled", "Disabled");
        disabled.value_set = true;
        disabled.selected = vec![false];
        state.form_fields = vec![active_unset, inactive_unset, disabled];
        state.cursor = 0;
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Active: [ ]"));
        assert!(output.contains("Inactive: not set"));
        assert!(output.contains("Disabled: [ ]"));
        assert!(!output.contains("true"));
        assert!(!output.contains("false"));
    }

    #[test]
    fn elicitation_dialog_renders_empty_text_fields_like_legacy_text_input() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let active_unset = ElicitationFormField::text("name", "Name");
        let inactive_unset = ElicitationFormField::text("email", "Email");
        let mut set_empty = ElicitationFormField::text("note", "Note");
        set_empty.value_set = true;
        state.form_fields = vec![active_unset, inactive_unset, set_empty];
        state.cursor = 0;
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Name: Type something…"));
        assert!(output.contains("Email: not set"));
        assert!(output.contains("Note:"));
        assert!(!output.contains("(empty)"));
    }

    #[test]
    fn elicitation_dialog_renders_expanded_schema_form_accordion() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut role = ElicitationFormField::select(
            "role",
            "Role",
            vec!["admin".to_string(), "viewer".to_string()],
        );
        role.expanded = true;
        role.option_cursor = 1;
        role.value_set = true;
        state.form_fields = vec![role];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Role: ▾"));
        assert!(output.contains("( ) admin"));
        assert!(output.contains("(o) viewer"));
    }

    #[test]
    fn elicitation_dialog_hides_collapsed_enum_arrow_when_inactive() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut role = ElicitationFormField::select(
            "role",
            "Role",
            vec!["admin".to_string(), "viewer".to_string()],
        );
        role.value_set = true;
        role.option_cursor = 1;
        let mut tone = ElicitationFormField::select(
            "tone",
            "Tone",
            vec!["brief".to_string(), "full".to_string()],
        );
        tone.value_set = true;
        tone.option_cursor = 1;
        state.form_fields = vec![role, tone];
        state.cursor = 0;
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Role: ▸ viewer"));
        assert!(output.contains("Tone: full"));
        assert!(!output.contains("Tone: ▸ full"));
    }

    #[test]
    fn elicitation_dialog_renders_invalid_enum_default_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut role = ElicitationFormField::select(
            "role",
            "Role",
            vec!["admin".to_string(), "viewer".to_string()],
        );
        role.value_set = true;
        role.text_value = "owner".to_string();
        role.validation_error =
            Some("Invalid option: expected one of \"admin\"|\"viewer\"".to_string());
        state.form_fields = vec![role];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Role: ▸ owner"));
        assert!(output.contains("Invalid option: expected one of \"admin\"|\"viewer\""));
        assert!(!output.contains("Role: ▸ admin"));
    }

    #[test]
    fn elicitation_dialog_renders_unknown_multi_select_default_values() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut tags = ElicitationFormField::multi_select(
            "tags",
            "Tags",
            vec!["fast".to_string(), "safe".to_string()],
        );
        tags.selected = vec![true, false];
        tags.extra_values = vec!["custom".to_string()];
        tags.value_set = true;
        state.form_fields = vec![tags];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Tags: ▸ fast, custom"));
        assert!(!output.contains("Tags: ▸ fast, safe"));
    }

    #[test]
    fn elicitation_dialog_renders_schema_form_button_focus() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut name = ElicitationFormField::text("name", "Name");
        name.text_value = "Ada".to_string();
        name.value_set = true;
        state.form_fields = vec![name];
        state.form_focused_button = Some(ElicitationFormButton::Accept);
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("✓ Name: Ada"));
        assert!(output.contains(">  Accept"));
        assert!(output.contains("  Decline"));
    }

    #[test]
    fn elicitation_dialog_renders_dynamic_schema_form_shortcut_hints() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        state.form_fields = vec![
            ElicitationFormField::boolean("enabled", "Enabled"),
            ElicitationFormField::select(
                "role",
                "Role",
                vec!["admin".to_string(), "viewer".to_string()],
            ),
        ];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let boolean_hint = renderer.render(&state.render());
        assert!(boolean_hint.contains("Backspace Unset"));
        assert!(boolean_hint.contains("Space Toggle"));

        state.cursor = 1;
        let collapsed_enum_hint = renderer.render(&state.render());
        assert!(collapsed_enum_hint.contains("→ Expand"));

        state.form_fields[1].expanded = true;
        let expanded_enum_hint = renderer.render(&state.render());
        assert!(expanded_enum_hint.contains("Space Select"));

        state.form_fields[1].expanded = false;
        state.form_focused_button = Some(ElicitationFormButton::Accept);
        let button_hint = renderer.render(&state.render());
        assert!(button_hint.contains("Esc Cancel  ↑↓ Navigate"));
        assert!(!button_hint.contains("Backspace Unset"));
        assert!(!button_hint.contains("Space Toggle"));
        assert!(!button_hint.contains("→ Expand"));
    }

    #[test]
    fn elicitation_dialog_renders_schema_form_status_column() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut resolving = ElicitationFormField::text("startsAt", "Starts");
        resolving.resolving = true;
        let mut invalid = ElicitationFormField::text("email", "Email");
        invalid.validation_error = Some("Must be a valid email address".to_string());
        let mut set = ElicitationFormField::text("name", "Name");
        set.text_value = "Ada".to_string();
        set.value_set = true;
        let mut required = ElicitationFormField::text("role", "Role");
        required.required = true;
        state.form_fields = vec![resolving, invalid, set, required];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 14).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("⠋ Starts"));
        assert!(output.contains("⚠ Email"));
        assert!(output.contains("✓ Name"));
        assert!(output.contains("* Role *"));
    }

    #[test]
    fn elicitation_dialog_animates_schema_form_resolving_spinner() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Profile", ElicitationType::Text);
        let mut resolving = ElicitationFormField::text("startsAt", "Starts");
        resolving.resolving = true;
        state.form_fields = vec![resolving];
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let first = renderer.render(&state.render());
        state.tick_resolving_spinner();
        let second = renderer.render(&state.render());

        assert!(first.contains("⠋ Starts"));
        assert!(second.contains("⠙ Starts"));
    }

    #[test]
    fn elicitation_dialog_windows_long_schema_form_fields() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Long form", ElicitationType::Text);
        for index in 0..6 {
            let mut field =
                ElicitationFormField::text(format!("field{index}"), format!("Field {index}"));
            field.text_value = format!("value-{index}");
            field.value_set = true;
            state.form_fields.push(field);
        }
        state.cursor = 4;
        state.form_max_visible_fields = Some(3);
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(90, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("↑ 3 more above"));
        assert!(!output.contains("Field 0"));
        assert!(output.contains("Field 3"));
        assert!(output.contains("Field 4"));
        assert!(output.contains("Field 5"));
        assert!(!output.contains("more below"));
    }

    #[test]
    fn elicitation_dialog_formats_schema_form_date_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ElicitationDialogState::new("Schedule", ElicitationType::Text);
        let mut day = ElicitationFormField::text("day", "Day");
        day.text_value = "2026-06-02".to_string();
        day.format = Some("date".to_string());
        day.value_set = true;
        let mut starts = ElicitationFormField::text("startsAt", "Starts");
        starts.text_value = "2026-06-02T15:30:00+08:00".to_string();
        starts.format = Some("date-time".to_string());
        starts.value_set = true;
        state.form_fields = vec![day, starts];
        state.cursor = 1;
        state.form_focused_button = Some(ElicitationFormButton::Accept);
        state.open = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Day: Tue, Jun 2, 2026"));
        assert!(output.contains("Starts: Tue, Jun 2, 2026, 3:30 PM GMT+08:00"));
    }

    #[test]
    fn question_view() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuestionViewState::new("What would you like to do?");
        state.options.push(QuestionOption::new("Continue"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Continue"));
    }

    #[test]
    fn file_permission_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = FilePermissionDialogState::new("/tmp/test.txt", "write");
        assert_eq!(state.file_path, "/tmp/test.txt");
    }

    #[test]
    fn trust_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = TrustDialogState::new("/home/user/project");
        assert_eq!(state.project_path, "/home/user/project");
    }

    #[test]
    fn skills_menu() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SkillsMenuState::new();
        state.skills.push(SkillEntry::new("commit", "builtin"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("commit"));
    }

    #[test]
    fn feedback_survey() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FeedbackSurveyState::new("How was your experience?");
        state.rating = Some(4);
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("experience"));
    }

    #[test]
    fn remote_session() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = RemoteSessionDialogState::new("my-session");
        state.status = RemoteSessionStatus::Connected;
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Connected"));
    }

    #[test]
    fn pr_badge() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PrBadgeState::new(123, "Fix bug");
        state.visible = true;
        state.status = "open".to_string();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("#123"));
    }
}
