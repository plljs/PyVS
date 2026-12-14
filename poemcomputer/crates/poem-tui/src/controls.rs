use crate::{SelectOption, TextStyle, TuiColor, TuiError, UiNode, select, status_bar};
use crate::{StatusBarState, TextInputState};

/// 文本控件。
///
/// 控件封装文本内容和样式，便于旧 Text 组件对照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextControl {
    /// 文本内容。
    pub text: String,
    /// 文本样式。
    pub style: TextStyle,
}

impl TextControl {
    /// 构造普通文本控件。
    ///
    /// `text` 是显示内容；返回值默认无样式。
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
        }
    }

    /// 渲染文本控件。
    ///
    /// 返回值是可离屏渲染节点。
    pub fn render(&self) -> UiNode {
        UiNode::styled_text(self.text.clone(), self.style.clone())
    }
}

/// Box 控件。
///
/// 控件表达标题、正文和子节点，复刻旧 Box 的低噪声终端布局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxControl {
    /// 可选标题。
    pub title: Option<String>,
    /// 子节点。
    pub children: Vec<UiNode>,
    /// 左侧缩进。
    pub padding_left: usize,
}

impl BoxControl {
    /// 创建 Box 控件。
    ///
    /// `children` 是子节点；返回值默认无标题。
    pub fn new(children: Vec<UiNode>) -> Self {
        Self {
            title: None,
            children,
            padding_left: 0,
        }
    }

    /// 设置标题。
    ///
    /// `title` 是标题文本；返回值保留链式构造。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 渲染 Box 控件。
    ///
    /// 返回值按标题和子节点纵向排列。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        if let Some(title) = &self.title {
            rows.push(UiNode::styled_text(title.clone(), TextStyle::bold()));
        }
        rows.extend(self.children.clone());
        UiNode::column(rows).with_padding_left(self.padding_left)
    }
}

/// 列表控件项。
///
/// 列表项保存主文本、详情和是否选中。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// 主文本。
    pub label: String,
    /// 详情文本。
    pub detail: Option<String>,
    /// 是否选中。
    pub selected: bool,
}

impl ListItem {
    /// 构造列表项。
    ///
    /// `label` 是主文本；返回值默认未选中。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            selected: false,
        }
    }
}

/// 列表控件。
///
/// 控件复刻旧 List 的指针、详情和空态展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListControl {
    /// 列表项。
    pub items: Vec<ListItem>,
    /// 空态文本。
    pub empty_text: String,
}

impl ListControl {
    /// 创建列表控件。
    ///
    /// `items` 是列表项；返回值包含默认空态。
    pub fn new(items: Vec<ListItem>) -> Self {
        Self {
            items,
            empty_text: "<empty>".to_string(),
        }
    }

    /// 渲染列表控件。
    ///
    /// 返回值使用一行一个项目。
    pub fn render(&self) -> UiNode {
        if self.items.is_empty() {
            return UiNode::styled_text(self.empty_text.clone(), TextStyle::dim());
        }
        UiNode::column(
            self.items
                .iter()
                .map(|item| {
                    let pointer = if item.selected { "> " } else { "  " };
                    let detail = item
                        .detail
                        .as_ref()
                        .map(|value| format!(" - {value}"))
                        .unwrap_or_default();
                    let style = if item.selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    };
                    UiNode::styled_text(format!("{pointer}{}{detail}", item.label), style)
                })
                .collect(),
        )
    }
}

/// Modal 控件。
///
/// 控件组合标题、正文和操作列表，复刻旧确认弹窗的离屏输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalControl {
    /// 标题。
    pub title: String,
    /// 正文。
    pub body: String,
    /// 操作项。
    pub actions: Vec<SelectOption>,
    /// 当前操作索引。
    pub selected_index: usize,
}

impl ModalControl {
    /// 创建 Modal 控件。
    ///
    /// `title` 是标题；`body` 是正文；`actions` 是操作项。
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        actions: Vec<SelectOption>,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            actions,
            selected_index: 0,
        }
    }

    /// 渲染 Modal 控件。
    ///
    /// 返回值包含标题、正文和操作选择列表。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        Ok(UiNode::column(vec![
            UiNode::styled_text(self.title.clone(), TextStyle::bold()),
            UiNode::text(self.body.clone()),
            UiNode::EmptyLine,
            select(&self.actions, self.selected_index)?,
        ]))
    }
}

/// 控件总览快照。
///
/// `input` 是输入框状态；`status` 是状态栏状态。
/// 返回值用于基础控件 golden 对照。
pub fn controls_overview(input: &TextInputState, status: &StatusBarState) -> UiNode {
    let mut selected = ListItem::new("PromptInput");
    selected.detail = Some("active".to_string());
    selected.selected = true;
    BoxControl::new(vec![
        TextControl::plain("PoemAI controls").render(),
        ListControl::new(vec![selected, ListItem::new("Messages")]).render(),
        input.render("Type a message"),
        status_bar(status),
    ])
    .with_title("Controls")
    .render()
}
