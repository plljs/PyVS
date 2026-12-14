use crate::{BorderStyle, KeyCode, KeyEvent, TextStyle, TuiColor, TuiError, UiNode};
use std::cmp::min;

/// 进度条状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressBarState {
    /// 当前值。
    pub value: usize,
    /// 最大值。
    pub max: usize,
    /// 进度条宽度（字符数）。
    pub width: usize,
    /// 已填充字符。
    pub fill_char: char,
    /// 未填充字符。
    pub empty_char: char,
}

impl ProgressBarState {
    /// 创建进度条。
    pub fn new(value: usize, max: usize, width: usize) -> Self {
        Self {
            value,
            max,
            width,
            fill_char: '█',
            empty_char: '░',
        }
    }

    /// 设置字符。
    pub fn with_chars(mut self, fill: char, empty: char) -> Self {
        self.fill_char = fill;
        self.empty_char = empty;
        self
    }

    /// 渲染进度条。
    pub fn render(&self) -> UiNode {
        let filled = if self.max == 0 {
            0
        } else {
            (self.value * self.width) / self.max
        };
        let filled = min(filled, self.width);
        let empty = self.width - filled;
        let bar: String =
            self.fill_char.to_string().repeat(filled) + &self.empty_char.to_string().repeat(empty);
        let pct = if self.max == 0 {
            0
        } else {
            (self.value * 100) / self.max
        };
        UiNode::row(vec![
            UiNode::text(bar),
            UiNode::styled_text(format!(" {pct}%"), TextStyle::dim()),
        ])
    }
}

/// Tab 项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabItem {
    /// 标签文本。
    pub label: String,
    /// 是否禁用。
    pub disabled: bool,
}

impl TabItem {
    /// 创建 Tab 项。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
        }
    }

    /// 设置禁用。
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

/// Tabs 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabsState {
    /// Tab 项。
    pub items: Vec<TabItem>,
    /// 选中索引。
    pub selected: usize,
}

impl TabsState {
    /// 创建 Tabs。
    pub fn new(items: Vec<TabItem>) -> Result<Self, TuiError> {
        if items.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: "Tabs must have at least one item".to_string(),
            });
        }
        Ok(Self { items, selected: 0 })
    }

    /// 向右切换。
    pub fn next(&mut self) {
        self.selected = min(self.selected + 1, self.items.len() - 1);
    }

    /// 向左切换。
    pub fn prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Left => self.prev(),
            KeyCode::Right => self.next(),
            _ => {}
        }
    }

    /// 渲染 Tabs。
    pub fn render(&self) -> UiNode {
        let tabs: Vec<UiNode> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let style = if item.disabled {
                    TextStyle::dim()
                } else if i == self.selected {
                    TextStyle::bold()
                } else {
                    TextStyle::default()
                };
                let prefix = if i == self.selected { "│ " } else { "  " };
                let suffix = if i == self.selected { " │" } else { "  " };
                UiNode::styled_text(format!("{prefix}{}{suffix}", item.label), style)
            })
            .collect();
        UiNode::row(tabs)
    }
}

/// 分隔线样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DividerStyle {
    /// 单线。
    Single,
    /// 双线。
    Double,
    /// 虚线。
    Dashed,
    /// 点线。
    Dotted,
}

impl DividerStyle {
    fn char(self) -> char {
        match self {
            DividerStyle::Single => '─',
            DividerStyle::Double => '═',
            DividerStyle::Dashed => '┄',
            DividerStyle::Dotted => '┈',
        }
    }
}

/// 渲染分隔线。
pub fn divider(width: usize) -> UiNode {
    UiNode::styled_text("─".repeat(width), TextStyle::dim())
}

/// 渲染带标签的分隔线。
pub fn divider_with_label(label: &str, width: usize) -> UiNode {
    let label_len = label.chars().count();
    if label_len + 4 >= width {
        return UiNode::styled_text(label.to_string(), TextStyle::dim());
    }
    let remaining = width - label_len - 4;
    let left = remaining / 2;
    let right = remaining - left;
    UiNode::styled_text(
        format!("{} {label} {}", "─".repeat(left), "─".repeat(right)),
        TextStyle::dim(),
    )
}

/// 渲染带样式的分隔线。
pub fn divider_styled(style: DividerStyle, width: usize) -> UiNode {
    UiNode::styled_text(style.char().to_string().repeat(width), TextStyle::dim())
}

/// StatusIcon 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusIcon {
    /// 成功。
    Success,
    /// 错误。
    Error,
    /// 警告。
    Warning,
    /// 信息。
    Info,
    /// 加载中。
    Loading,
    /// 禁用。
    Disabled,
}

impl StatusIcon {
    /// 返回图标字符。
    pub fn char(self) -> &'static str {
        match self {
            StatusIcon::Success => "✓",
            StatusIcon::Error => "✗",
            StatusIcon::Warning => "⚠",
            StatusIcon::Info => "ℹ",
            StatusIcon::Loading => "↻",
            StatusIcon::Disabled => "○",
        }
    }

    /// 返回图标颜色。
    pub fn color(self) -> TuiColor {
        match self {
            StatusIcon::Success => TuiColor::Success,
            StatusIcon::Error => TuiColor::Error,
            StatusIcon::Warning => TuiColor::Warning,
            StatusIcon::Info => TuiColor::Suggestion,
            StatusIcon::Loading => TuiColor::Suggestion,
            StatusIcon::Disabled => TuiColor::Dim,
        }
    }
}

/// 渲染状态图标。
pub fn status_icon(icon: StatusIcon) -> UiNode {
    UiNode::styled_text(icon.char(), TextStyle::color(icon.color()))
}

/// 渲染带文本的状态图标。
pub fn status_icon_with_text(icon: StatusIcon, text: &str) -> UiNode {
    UiNode::row(vec![
        UiNode::styled_text(format!("{} ", icon.char()), TextStyle::color(icon.color())),
        UiNode::text(text),
    ])
}

/// 带边框的 Pane。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorderedPane {
    /// 标题。
    pub title: Option<String>,
    /// 子节点。
    pub children: Vec<UiNode>,
    /// 边框样式。
    pub border: BorderStyle,
    /// 宽度。
    pub width: usize,
}

impl BorderedPane {
    /// 创建 Pane。
    pub fn new(children: Vec<UiNode>) -> Self {
        Self {
            title: None,
            children,
            border: BorderStyle::Round,
            width: 40,
        }
    }

    /// 设置标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 设置边框样式。
    pub fn with_border(mut self, border: BorderStyle) -> Self {
        self.border = border;
        self
    }

    /// 设置宽度。
    pub fn with_width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// 渲染 Pane。
    pub fn render(&self) -> UiNode {
        let chars = self.border.chars();
        let mut rows = Vec::new();

        if let Some(chars) = chars {
            let inner_width = self.width.saturating_sub(2);

            // 顶部边框
            let top = if let Some(title) = &self.title {
                let title_len = title.chars().count();
                if title_len + 4 < inner_width {
                    let remaining = inner_width - title_len - 2;
                    format!("{} {title} {}", chars[4], chars[0].repeat(remaining))
                } else {
                    format!("{}{}", chars[4], chars[0].repeat(inner_width))
                }
            } else {
                format!("{}{}", chars[4], chars[0].repeat(inner_width))
            };
            rows.push(UiNode::text(top));

            // 内容（带左侧边框和缩进）
            for child in &self.children {
                rows.push(
                    UiNode::row(vec![
                        UiNode::text(chars[1].to_string()),
                        UiNode::text(" "),
                        child.clone(),
                    ])
                    .with_padding_left(1),
                );
            }

            // 底部边框
            let bottom = format!("{}{}", chars[7], chars[0].repeat(inner_width));
            rows.push(UiNode::text(bottom));
        } else {
            if let Some(title) = &self.title {
                rows.push(UiNode::styled_text(title, TextStyle::bold()));
            }
            rows.extend(self.children.clone());
        }

        UiNode::column(rows)
    }
}

/// 列表项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignListItem {
    /// 主文本。
    pub text: String,
    /// 描述文本。
    pub description: Option<String>,
    /// 图标。
    pub icon: Option<StatusIcon>,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否选中。
    pub selected: bool,
}

impl DesignListItem {
    /// 创建列表项。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            description: None,
            icon: None,
            disabled: false,
            selected: false,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置图标。
    pub fn with_icon(mut self, icon: StatusIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 设置禁用。
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// 设置选中。
    pub fn selected(mut self) -> Self {
        self.selected = true;
        self
    }

    /// 渲染列表项。
    pub fn render(&self) -> UiNode {
        let mut items = Vec::new();

        // 图标
        if let Some(icon) = self.icon {
            items.push(UiNode::styled_text(
                format!("{} ", icon.char()),
                TextStyle::color(icon.color()),
            ));
        }

        // 选中指示器
        if self.selected {
            items.push(UiNode::styled_text(
                "▸ ",
                TextStyle::color(TuiColor::Success),
            ));
        } else {
            items.push(UiNode::text("  "));
        }

        // 主文本
        let text_style = if self.disabled {
            TextStyle::dim()
        } else if self.selected {
            TextStyle::bold()
        } else {
            TextStyle::default()
        };
        items.push(UiNode::styled_text(&self.text, text_style));

        // 描述
        if let Some(desc) = &self.description {
            items.push(UiNode::styled_text(format!(" - {desc}"), TextStyle::dim()));
        }

        UiNode::row(items)
    }
}

/// 对话框状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogState {
    /// 标题。
    pub title: String,
    /// 内容行。
    pub content: Vec<String>,
    /// 按钮。
    pub buttons: Vec<DialogButton>,
    /// 选中的按钮索引。
    pub selected_button: usize,
    /// 是否显示。
    pub visible: bool,
}

/// 对话框按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogButton {
    /// 按钮文本。
    pub label: String,
    /// 是否为默认按钮。
    pub is_default: bool,
    /// 是否禁用。
    pub disabled: bool,
}

impl DialogButton {
    /// 创建按钮。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            is_default: false,
            disabled: false,
        }
    }

    /// 设置为默认按钮。
    pub fn as_default(mut self) -> Self {
        self.is_default = true;
        self
    }

    /// 设置禁用。
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

impl DialogState {
    /// 创建对话框。
    pub fn new(title: impl Into<String>, content: Vec<String>) -> Self {
        Self {
            title: title.into(),
            content,
            buttons: Vec::new(),
            selected_button: 0,
            visible: true,
        }
    }

    /// 添加按钮。
    pub fn with_button(mut self, button: DialogButton) -> Self {
        self.buttons.push(button);
        self
    }

    /// 选择下一个按钮。
    pub fn next_button(&mut self) {
        if !self.buttons.is_empty() {
            self.selected_button = (self.selected_button + 1) % self.buttons.len();
        }
    }

    /// 选择上一个按钮。
    pub fn prev_button(&mut self) {
        if !self.buttons.is_empty() {
            self.selected_button = if self.selected_button == 0 {
                self.buttons.len() - 1
            } else {
                self.selected_button - 1
            };
        }
    }

    /// 获取选中的按钮标签。
    pub fn selected_button_label(&self) -> Option<&str> {
        self.buttons
            .get(self.selected_button)
            .map(|b| b.label.as_str())
    }

    /// 关闭对话框。
    pub fn close(&mut self) {
        self.visible = false;
    }

    /// 渲染对话框。
    pub fn render(&self) -> UiNode {
        if !self.visible {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::styled_text(&self.title, TextStyle::bold()));
        rows.push(divider_with_label("", 40));

        // 内容
        for line in &self.content {
            rows.push(UiNode::text(line));
        }

        rows.push(UiNode::EmptyLine);

        // 按钮
        let buttons: Vec<UiNode> = self
            .buttons
            .iter()
            .enumerate()
            .map(|(i, button)| {
                let style = if button.disabled {
                    TextStyle::dim()
                } else if i == self.selected_button {
                    TextStyle::color(TuiColor::Success)
                } else {
                    TextStyle::default()
                };
                let prefix = if i == self.selected_button { "[" } else { " " };
                let suffix = if i == self.selected_button { "]" } else { " " };
                UiNode::styled_text(format!("{}{}{}", prefix, button.label, suffix), style)
            })
            .collect();
        rows.push(UiNode::row(buttons));

        let pane = BorderedPane::new(rows)
            .with_title(&self.title)
            .with_border(BorderStyle::Round)
            .with_width(44);

        pane.render()
    }
}

/// 加载状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadingState {
    /// 加载消息。
    pub message: String,
    /// 进度（0-100，None 表示不确定）。
    pub progress: Option<usize>,
    /// 已用时间（秒）。
    pub elapsed_secs: u64,
    /// Spinner 帧索引。
    pub frame: usize,
}

/// Spinner 字符。
const LOADING_SPINNER_CHARS: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

impl LoadingState {
    /// 创建加载状态。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            progress: None,
            elapsed_secs: 0,
            frame: 0,
        }
    }

    /// 设置进度。
    pub fn with_progress(mut self, progress: usize) -> Self {
        self.progress = Some(progress.min(100));
        self
    }

    /// 更新帧。
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1) % LOADING_SPINNER_CHARS.len();
    }

    /// 渲染加载状态。
    pub fn render(&self) -> UiNode {
        let spinner = LOADING_SPINNER_CHARS[self.frame];
        let mut items = vec![
            UiNode::styled_text(format!("{spinner} "), TextStyle::color(TuiColor::AnsiCyan)),
            UiNode::text(&self.message),
        ];

        // 进度条
        if let Some(progress) = self.progress {
            let bar = ProgressBarState::new(progress, 100, 20);
            items.push(UiNode::text(" "));
            items.push(bar.render());
        }

        // 时间
        if self.elapsed_secs > 0 {
            items.push(UiNode::styled_text(
                format!("  {}s", self.elapsed_secs),
                TextStyle::dim(),
            ));
        }

        UiNode::row(items)
    }
}

/// 渲染列表。
pub fn list_view(items: &[DesignListItem]) -> UiNode {
    let rows: Vec<UiNode> = items.iter().map(|item| item.render()).collect();
    UiNode::column(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_bar_renders() {
        let bar = ProgressBarState::new(5, 10, 20);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&bar.render());
        assert!(output.contains("50%"));
    }

    #[test]
    fn progress_bar_full() {
        let bar = ProgressBarState::new(10, 10, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(30, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&bar.render());
        assert!(output.contains("100%"));
    }

    #[test]
    fn progress_bar_empty() {
        let bar = ProgressBarState::new(0, 10, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(30, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&bar.render());
        assert!(output.contains("0%"));
    }

    #[test]
    fn tabs_render_selected() {
        let tabs = TabsState::new(vec![
            TabItem::new("General"),
            TabItem::new("Advanced"),
            TabItem::new("About"),
        ])
        .unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&tabs.render());
        assert!(output.contains("General"));
        assert!(output.contains("Advanced"));
    }

    #[test]
    fn tabs_navigation() {
        let mut tabs = TabsState::new(vec![
            TabItem::new("A"),
            TabItem::new("B"),
            TabItem::new("C"),
        ])
        .unwrap();
        assert_eq!(tabs.selected, 0);
        tabs.next();
        assert_eq!(tabs.selected, 1);
        tabs.next();
        assert_eq!(tabs.selected, 2);
        tabs.next();
        assert_eq!(tabs.selected, 2); // clamped
        tabs.prev();
        assert_eq!(tabs.selected, 1);
    }

    #[test]
    fn tabs_rejects_empty() {
        assert!(TabsState::new(vec![]).is_err());
    }

    #[test]
    fn tabs_with_disabled() {
        let tabs = TabsState::new(vec![
            TabItem::new("Active"),
            TabItem::new("Disabled").disabled(),
        ])
        .unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&tabs.render());
        assert!(output.contains("Active"));
        assert!(output.contains("Disabled"));
    }

    #[test]
    fn divider_snapshot() {
        let node = divider(20);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert_eq!(output.chars().count(), 20);
    }

    #[test]
    fn divider_with_label_snapshot() {
        let node = divider_with_label("Section", 30);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("Section"));
    }

    #[test]
    fn divider_styled_types() {
        let single = divider_styled(DividerStyle::Single, 5);
        let double = divider_styled(DividerStyle::Double, 5);
        let r = crate::Renderer::new(
            crate::Viewport::new(20, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let s1 = r.render(&single);
        let s2 = r.render(&double);
        assert_eq!(s1, "─────");
        assert_eq!(s2, "═════");
    }

    #[test]
    fn status_icon_chars() {
        assert_eq!(StatusIcon::Success.char(), "✓");
        assert_eq!(StatusIcon::Error.char(), "✗");
        assert_eq!(StatusIcon::Warning.char(), "⚠");
        assert_eq!(StatusIcon::Info.char(), "ℹ");
        assert_eq!(StatusIcon::Loading.char(), "↻");
        assert_eq!(StatusIcon::Disabled.char(), "○");
    }

    #[test]
    fn status_icon_with_text_snapshot() {
        let node = status_icon_with_text(StatusIcon::Success, "Connected");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("✓"));
        assert!(output.contains("Connected"));
    }

    #[test]
    fn bordered_pane_snapshot() {
        let pane = BorderedPane::new(vec![UiNode::text("content")])
            .with_title("Title")
            .with_width(30);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&pane.render());
        assert!(output.contains("Title"));
        assert!(output.contains("content"));
    }

    #[test]
    fn bordered_pane_no_title() {
        let pane = BorderedPane::new(vec![UiNode::text("body")]).with_width(20);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(30, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&pane.render());
        assert!(output.contains("body"));
    }

    #[test]
    fn list_item_renders() {
        let item = DesignListItem::new("Test item")
            .with_description("A test item")
            .with_icon(StatusIcon::Success);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&item.render());
        assert!(output.contains("Test item"));
        assert!(output.contains("A test item"));
        assert!(output.contains("✓"));
    }

    #[test]
    fn list_item_selected() {
        let item = DesignListItem::new("Selected").selected();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&item.render());
        assert!(output.contains("Selected"));
        assert!(output.contains("▸"));
    }

    #[test]
    fn list_view_renders() {
        let items = vec![
            DesignListItem::new("Item 1"),
            DesignListItem::new("Item 2"),
            DesignListItem::new("Item 3"),
        ];
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list_view(&items));
        assert!(output.contains("Item 1"));
        assert!(output.contains("Item 2"));
        assert!(output.contains("Item 3"));
    }

    #[test]
    fn dialog_renders() {
        let dialog = DialogState::new("Confirm", vec!["Are you sure?".to_string()])
            .with_button(DialogButton::new("Cancel"))
            .with_button(DialogButton::new("OK").as_default());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(50, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&dialog.render());
        assert!(output.contains("Confirm"));
        assert!(output.contains("Are you sure?"));
        assert!(output.contains("OK"));
    }

    #[test]
    fn dialog_button_navigation() {
        let mut dialog = DialogState::new("Test", vec!["Content".to_string()])
            .with_button(DialogButton::new("No"))
            .with_button(DialogButton::new("Yes"));
        assert_eq!(dialog.selected_button, 0);
        dialog.next_button();
        assert_eq!(dialog.selected_button, 1);
        dialog.prev_button();
        assert_eq!(dialog.selected_button, 0);
    }

    #[test]
    fn loading_state_renders() {
        let loading = LoadingState::new("Loading...");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(30, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&loading.render());
        assert!(output.contains("Loading..."));
    }

    #[test]
    fn loading_state_with_progress() {
        let loading = LoadingState::new("Downloading").with_progress(50);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&loading.render());
        assert!(output.contains("Downloading"));
        assert!(output.contains("50%"));
    }
}
