use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::t;

/// 选择项。
///
/// 该结构对应旧 `Select` 组件的选项输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    /// 选项值。
    pub value: String,
    /// 显示文案。
    pub label: String,
    /// 是否为推荐选项。
    pub recommended: bool,
    /// 是否禁用该选项。
    pub disabled: bool,
    /// 是否为可输入选项。
    pub input: bool,
    /// 输入选项的初始值。
    pub initial_value: Option<String>,
    /// 输入为空时是否允许提交，用于取消类输入选项。
    pub allow_empty_submit_to_cancel: bool,
    /// 输入为空时显示的占位文本。
    pub placeholder: Option<String>,
}

impl SelectOption {
    /// 构造选择项。
    ///
    /// `value` 是内部值；`label` 是显示文案；`recommended` 表示是否追加推荐标记。
    pub fn new(value: impl Into<String>, label: impl Into<String>, recommended: bool) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            recommended,
            disabled: false,
            input: false,
            initial_value: None,
            allow_empty_submit_to_cancel: false,
            placeholder: None,
        }
    }

    /// 标记选择项是否禁用。
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 标记选择项为可输入选项。
    pub fn with_input(mut self, initial_value: impl Into<String>) -> Self {
        self.input = true;
        self.initial_value = Some(initial_value.into());
        self
    }

    /// 设置输入选项是否允许空值提交。
    pub fn with_allow_empty_submit_to_cancel(mut self, allow: bool) -> Self {
        self.allow_empty_submit_to_cancel = allow;
        self
    }

    /// 设置输入选项占位文本。
    pub fn with_placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }
}

/// 构造面板组件。
///
/// `children` 是面板内部内容；返回值是带纵向排列的节点。
/// 当前面板不绘制外框，对齐旧 Doctor 中 `Pane` 的低噪声输出风格。
pub fn pane(children: Vec<UiNode>) -> UiNode {
    UiNode::column(children)
}

/// 构造选择列表组件。
///
/// `options` 是选项集合；`selected_index` 是当前选中项。
/// 返回值使用 `>` 指针和推荐标记渲染，便于旧 UI 快照对照。
pub fn select(options: &[SelectOption], selected_index: usize) -> Result<UiNode, TuiError> {
    if options.is_empty() {
        return Err(TuiError::InvalidInput {
            reason: t("tui.error.selectListEmpty"),
        });
    }
    if selected_index >= options.len() {
        return Err(TuiError::InvalidInput {
            reason: t("tui.error.selectedIndexOutOfRange"),
        });
    }
    let rows = options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let prefix = if index == selected_index { "> " } else { "  " };
            let suffix = if option.recommended {
                " (recommended)"
            } else {
                ""
            };
            let style = if index == selected_index {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            UiNode::styled_text(format!("{prefix}{}{suffix}", option.label), style)
        })
        .collect();
    Ok(UiNode::column(rows))
}

/// 构造权限对话框。
///
/// `title` 是标题；`body` 是说明文本；`options` 是选择项。
/// 返回值不处理键盘事件，只生成可快照 UI。
pub fn permission_dialog(
    title: impl Into<String>,
    body: impl Into<String>,
    options: &[SelectOption],
    selected_index: usize,
) -> Result<UiNode, TuiError> {
    Ok(pane(vec![
        UiNode::styled_text(title, TextStyle::bold()),
        UiNode::text(body),
        UiNode::EmptyLine,
        select(options, selected_index)?,
    ]))
}
