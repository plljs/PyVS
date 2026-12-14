//! 布局增强模块。
//!
//! 提供响应式布局、分屏、模态对话框和弹出菜单支持。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode};

// ── 响应式布局 ──

/// 断点尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Breakpoint {
    /// 窄屏 (< 40 列)。
    Narrow,
    /// 中等屏 (40-80 列)。
    Medium,
    /// 宽屏 (> 80 列)。
    Wide,
}

impl Breakpoint {
    /// 从终端宽度推断断点。
    pub fn from_width(width: usize) -> Self {
        if width < 40 {
            Breakpoint::Narrow
        } else if width <= 80 {
            Breakpoint::Medium
        } else {
            Breakpoint::Wide
        }
    }
}

/// 响应式值。
///
/// 根据断点返回不同值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponsiveValue<T: Clone> {
    /// 窄屏值。
    pub narrow: T,
    /// 中等屏值。
    pub medium: T,
    /// 宽屏值。
    pub wide: T,
}

impl<T: Clone> ResponsiveValue<T> {
    /// 创建响应式值。
    pub fn new(narrow: T, medium: T, wide: T) -> Self {
        Self {
            narrow,
            medium,
            wide,
        }
    }

    /// 根据断点获取值。
    pub fn resolve(&self, breakpoint: Breakpoint) -> &T {
        match breakpoint {
            Breakpoint::Narrow => &self.narrow,
            Breakpoint::Medium => &self.medium,
            Breakpoint::Wide => &self.wide,
        }
    }
}

/// 响应式布局配置。
#[derive(Debug, Clone)]
pub struct ResponsiveLayout {
    /// 当前断点。
    pub breakpoint: Breakpoint,
    /// 侧边栏宽度（列数）。
    pub sidebar_width: ResponsiveValue<usize>,
    /// 是否显示侧边栏。
    pub show_sidebar: ResponsiveValue<bool>,
    /// 内容区域最大宽度。
    pub max_content_width: ResponsiveValue<usize>,
}

impl ResponsiveLayout {
    /// 创建默认响应式布局。
    pub fn default_for_width(width: usize) -> Self {
        let breakpoint = Breakpoint::from_width(width);
        Self {
            breakpoint,
            sidebar_width: ResponsiveValue::new(0, 20, 30),
            show_sidebar: ResponsiveValue::new(false, true, true),
            max_content_width: ResponsiveValue::new(40, 60, 100),
        }
    }

    /// 更新断点。
    pub fn update_width(&mut self, width: usize) {
        self.breakpoint = Breakpoint::from_width(width);
    }

    /// 侧边栏宽度。
    pub fn sidebar_width(&self) -> usize {
        *self.sidebar_width.resolve(self.breakpoint)
    }

    /// 是否显示侧边栏。
    pub fn should_show_sidebar(&self) -> bool {
        *self.show_sidebar.resolve(self.breakpoint)
    }

    /// 内容区域宽度。
    pub fn content_width(&self, total_width: usize) -> usize {
        let max = *self.max_content_width.resolve(self.breakpoint);
        let sidebar = if self.should_show_sidebar() {
            self.sidebar_width()
        } else {
            0
        };
        (total_width - sidebar).min(max)
    }
}

// ── 分屏布局 ──

/// 分屏方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// 水平分屏（左右）。
    Horizontal,
    /// 垂直分屏（上下）。
    Vertical,
}

/// 分屏面板。
#[derive(Debug, Clone)]
pub struct SplitPane {
    /// 面板 ID。
    pub id: String,
    /// 相对大小 (0.0 - 1.0)。
    pub ratio: f64,
    /// 最小尺寸（行或列）。
    pub min_size: usize,
    /// 是否聚焦。
    pub focused: bool,
}

impl SplitPane {
    /// 创建分屏面板。
    pub fn new(id: impl Into<String>, ratio: f64) -> Self {
        Self {
            id: id.into(),
            ratio,
            min_size: 1,
            focused: false,
        }
    }
}

/// 分屏布局管理器。
#[derive(Debug, Clone)]
pub struct SplitLayout {
    /// 分屏方向。
    pub direction: SplitDirection,
    /// 面板列表。
    pub panes: Vec<SplitPane>,
    /// 聚焦面板索引。
    pub focused_index: usize,
    /// 分割位置（绝对值，覆盖 ratio）。
    pub split_position: Option<usize>,
}

impl SplitLayout {
    /// 创建水平分屏。
    pub fn horizontal(panes: Vec<SplitPane>) -> Self {
        Self {
            direction: SplitDirection::Horizontal,
            panes,
            focused_index: 0,
            split_position: None,
        }
    }

    /// 创建垂直分屏。
    pub fn vertical(panes: Vec<SplitPane>) -> Self {
        Self {
            direction: SplitDirection::Vertical,
            panes,
            focused_index: 0,
            split_position: None,
        }
    }

    /// 切换聚焦到下一个面板。
    pub fn focus_next(&mut self) {
        if !self.panes.is_empty() {
            self.panes[self.focused_index].focused = false;
            self.focused_index = (self.focused_index + 1) % self.panes.len();
            self.panes[self.focused_index].focused = true;
        }
    }

    /// 切换聚焦到上一个面板。
    pub fn focus_prev(&mut self) {
        if !self.panes.is_empty() {
            self.panes[self.focused_index].focused = false;
            if self.focused_index == 0 {
                self.focused_index = self.panes.len() - 1;
            } else {
                self.focused_index -= 1;
            }
            self.panes[self.focused_index].focused = true;
        }
    }

    /// 计算各面板的实际尺寸。
    pub fn compute_sizes(&self, total_size: usize) -> Vec<usize> {
        if self.panes.is_empty() {
            return Vec::new();
        }

        // 如果有绝对分割位置
        if let Some(pos) = self.split_position {
            let clamped = pos.max(self.panes[0].min_size);
            let remaining = total_size.saturating_sub(clamped);
            return vec![clamped, remaining];
        }

        // 按比例分配
        let total_ratio: f64 = self.panes.iter().map(|p| p.ratio).sum();
        let mut sizes: Vec<usize> = self
            .panes
            .iter()
            .map(|p| ((p.ratio / total_ratio) * total_size as f64).round() as usize)
            .collect();

        // 确保最小尺寸
        for (i, pane) in self.panes.iter().enumerate() {
            if sizes[i] < pane.min_size {
                sizes[i] = pane.min_size;
            }
        }

        // 调整最后一个面板以填满空间
        let used: usize = sizes.iter().take(sizes.len() - 1).sum();
        if let Some(last) = sizes.last_mut() {
            *last = total_size.saturating_sub(used);
        }

        sizes
    }

    /// 渲染分屏布局（为每个面板调用渲染函数）。
    pub fn render<F>(&self, total_size: usize, render_pane: F) -> UiNode
    where
        F: Fn(&str, usize, bool) -> UiNode,
    {
        let sizes = self.compute_sizes(total_size);
        let children: Vec<UiNode> = self
            .panes
            .iter()
            .zip(sizes.iter())
            .map(|(pane, &size)| render_pane(&pane.id, size, pane.focused))
            .collect();

        match self.direction {
            SplitDirection::Horizontal => UiNode::row(children),
            SplitDirection::Vertical => UiNode::column(children),
        }
    }
}

// ── 模态对话框 ──

/// 模态对话框状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalDialog {
    /// 标题。
    pub title: String,
    /// 内容行。
    pub content: Vec<String>,
    /// 按钮列表。
    pub buttons: Vec<String>,
    /// 选中按钮索引。
    pub selected_button: usize,
    /// 是否已关闭。
    pub closed: bool,
    /// 宽度百分比 (0-100)。
    pub width_percent: usize,
}

impl ModalDialog {
    /// 创建模态对话框。
    pub fn new(title: impl Into<String>, content: Vec<String>, buttons: Vec<String>) -> Self {
        Self {
            title: title.into(),
            content,
            buttons,
            selected_button: 0,
            closed: false,
            width_percent: 60,
        }
    }

    /// 确认对话框。
    pub fn confirm(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(
            title,
            vec![message.into()],
            vec!["OK".to_string(), "Cancel".to_string()],
        )
    }

    /// 警告对话框。
    pub fn alert(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(title, vec![message.into()], vec!["OK".to_string()])
    }

    /// 向左选择按钮。
    pub fn select_prev(&mut self) {
        if self.selected_button > 0 {
            self.selected_button -= 1;
        }
    }

    /// 向右选择按钮。
    pub fn select_next(&mut self) {
        if self.selected_button + 1 < self.buttons.len() {
            self.selected_button += 1;
        }
    }

    /// 确认选择。
    pub fn confirm_select(&mut self) {
        self.closed = true;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.closed = true,
            KeyCode::Left => self.select_prev(),
            KeyCode::Right => self.select_next(),
            KeyCode::Enter | KeyCode::Char(' ') => self.confirm_select(),
            _ => {}
        }
    }

    /// 渲染模态对话框。
    pub fn render(&self) -> UiNode {
        let mut rows = vec![UiNode::styled_text(&self.title, TextStyle::bold())];
        rows.push(UiNode::EmptyLine);

        for line in &self.content {
            rows.push(UiNode::text(line));
        }

        rows.push(UiNode::EmptyLine);

        // 按钮行
        let buttons: Vec<UiNode> = self
            .buttons
            .iter()
            .enumerate()
            .map(|(i, btn)| {
                let style = if i == self.selected_button {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                let text = if i == self.selected_button {
                    format!("[{btn}]")
                } else {
                    format!(" {btn} ")
                };
                UiNode::styled_text(text, style)
            })
            .collect();

        let mut button_row = vec![UiNode::text("  ")];
        for (i, btn_node) in buttons.into_iter().enumerate() {
            if i > 0 {
                button_row.push(UiNode::text("  "));
            }
            button_row.push(btn_node);
        }
        rows.push(UiNode::row(button_row));

        UiNode::column(rows)
    }
}

// ── 弹出菜单 ──

/// 菜单项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// 标签。
    pub label: String,
    /// 快捷键标签。
    pub shortcut: Option<String>,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否为分隔线。
    pub separator: bool,
}

impl MenuItem {
    /// 创建菜单项。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            shortcut: None,
            disabled: false,
            separator: false,
        }
    }

    /// 设置快捷键。
    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// 设置禁用。
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// 创建分隔线。
    pub fn separator() -> Self {
        Self {
            label: String::new(),
            shortcut: None,
            disabled: false,
            separator: true,
        }
    }
}

/// 弹出菜单状态。
#[derive(Debug, Clone)]
pub struct PopupMenu {
    /// 菜单项。
    pub items: Vec<MenuItem>,
    /// 选中索引。
    pub selected: usize,
    /// 是否已关闭。
    pub closed: bool,
    /// 选中的项索引（确认后）。
    pub chosen: Option<usize>,
    /// 位置提示（列，行）。
    pub position: (usize, usize),
}

impl PopupMenu {
    /// 创建弹出菜单。
    pub fn new(items: Vec<MenuItem>, position: (usize, usize)) -> Self {
        Self {
            items,
            selected: 0,
            closed: false,
            chosen: None,
            position,
        }
    }

    /// 向下移动（跳过分隔线和禁用项）。
    pub fn move_down(&mut self) {
        let mut next = self.selected + 1;
        while next < self.items.len() {
            if !self.items[next].separator && !self.items[next].disabled {
                self.selected = next;
                return;
            }
            next += 1;
        }
    }

    /// 向上移动（跳过分隔线和禁用项）。
    pub fn move_up(&mut self) {
        let mut prev = self.selected;
        while prev > 0 {
            prev -= 1;
            if !self.items[prev].separator && !self.items[prev].disabled {
                self.selected = prev;
                return;
            }
        }
    }

    /// 选择当前项。
    pub fn select(&mut self) {
        if !self.items[self.selected].separator && !self.items[self.selected].disabled {
            self.chosen = Some(self.selected);
            self.closed = true;
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.closed = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter | KeyCode::Char(' ') => self.select(),
            _ => {}
        }
    }

    /// 渲染弹出菜单。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        for (i, item) in self.items.iter().enumerate() {
            if item.separator {
                rows.push(UiNode::styled_text("─".repeat(20), TextStyle::dim()));
                continue;
            }

            let selected = i == self.selected;
            let pointer = if selected { "▸ " } else { "  " };
            let style = if item.disabled {
                TextStyle::dim()
            } else if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            let shortcut = item
                .shortcut
                .as_deref()
                .map(|s| format!("  {s}"))
                .unwrap_or_default();

            rows.push(UiNode::styled_text(
                format!("{pointer}{}{shortcut}", item.label),
                style,
            ));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 响应式布局测试 ──

    #[test]
    fn breakpoint_from_width() {
        assert_eq!(Breakpoint::from_width(30), Breakpoint::Narrow);
        assert_eq!(Breakpoint::from_width(60), Breakpoint::Medium);
        assert_eq!(Breakpoint::from_width(120), Breakpoint::Wide);
    }

    #[test]
    fn responsive_value_resolve() {
        let val = ResponsiveValue::new("n", "m", "w");
        assert_eq!(*val.resolve(Breakpoint::Narrow), "n");
        assert_eq!(*val.resolve(Breakpoint::Medium), "m");
        assert_eq!(*val.resolve(Breakpoint::Wide), "w");
    }

    #[test]
    fn responsive_layout_sidebar() {
        let mut layout = ResponsiveLayout::default_for_width(30);
        assert!(!layout.should_show_sidebar());
        assert_eq!(layout.sidebar_width(), 0);

        layout.update_width(60);
        assert!(layout.should_show_sidebar());
        assert_eq!(layout.sidebar_width(), 20);

        layout.update_width(120);
        assert!(layout.should_show_sidebar());
        assert_eq!(layout.sidebar_width(), 30);
    }

    // ── 分屏测试 ──

    #[test]
    fn split_layout_horizontal() {
        let layout = SplitLayout::horizontal(vec![
            SplitPane::new("left", 0.3),
            SplitPane::new("right", 0.7),
        ]);
        let sizes = layout.compute_sizes(100);
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes[0] + sizes[1], 100);
    }

    #[test]
    fn split_layout_vertical() {
        let layout = SplitLayout::vertical(vec![
            SplitPane::new("top", 0.5),
            SplitPane::new("bottom", 0.5),
        ]);
        let sizes = layout.compute_sizes(24);
        assert_eq!(sizes[0] + sizes[1], 24);
    }

    #[test]
    fn split_layout_focus() {
        let mut layout = SplitLayout::horizontal(vec![
            SplitPane::new("left", 0.5),
            SplitPane::new("right", 0.5),
        ]);
        assert_eq!(layout.focused_index, 0);
        layout.focus_next();
        assert_eq!(layout.focused_index, 1);
        layout.focus_next();
        assert_eq!(layout.focused_index, 0); // wraps
    }

    #[test]
    fn split_layout_min_size() {
        let layout = SplitLayout::horizontal(vec![
            SplitPane::new("left", 0.1).with_min_size(10),
            SplitPane::new("right", 0.9),
        ]);
        let sizes = layout.compute_sizes(100);
        assert!(sizes[0] >= 10);
    }

    impl SplitPane {
        fn with_min_size(mut self, min: usize) -> Self {
            self.min_size = min;
            self
        }
    }

    // ── 模态对话框测试 ──

    #[test]
    fn modal_confirm_render() {
        let modal = ModalDialog::confirm("Confirm", "Are you sure?");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&modal.render());
        assert!(output.contains("Confirm"));
        assert!(output.contains("Are you sure?"));
        assert!(output.contains("OK"));
    }

    #[test]
    fn modal_button_navigation() {
        let mut modal = ModalDialog::confirm("Test", "Message");
        assert_eq!(modal.selected_button, 0);
        modal.select_next();
        assert_eq!(modal.selected_button, 1);
        modal.select_prev();
        assert_eq!(modal.selected_button, 0);
    }

    #[test]
    fn modal_confirm_close() {
        let mut modal = ModalDialog::confirm("Test", "Message");
        assert!(!modal.closed);
        modal.confirm_select();
        assert!(modal.closed);
    }

    #[test]
    fn modal_escape_close() {
        let mut modal = ModalDialog::confirm("Test", "Message");
        modal.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(modal.closed);
    }

    // ── 弹出菜单测试 ──

    #[test]
    fn popup_menu_render() {
        let menu = PopupMenu::new(
            vec![
                MenuItem::new("Cut").with_shortcut("Ctrl+X"),
                MenuItem::new("Copy").with_shortcut("Ctrl+C"),
                MenuItem::separator(),
                MenuItem::new("Paste").with_shortcut("Ctrl+V"),
            ],
            (10, 5),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&menu.render());
        assert!(output.contains("Cut"));
        assert!(output.contains("Copy"));
        assert!(output.contains("Paste"));
    }

    #[test]
    fn popup_menu_navigation() {
        let mut menu = PopupMenu::new(
            vec![
                MenuItem::new("A"),
                MenuItem::separator(),
                MenuItem::new("B"),
                MenuItem::new("C"),
            ],
            (0, 0),
        );
        assert_eq!(menu.selected, 0);
        menu.move_down();
        // Should skip separator
        assert_eq!(menu.selected, 2);
        menu.move_down();
        assert_eq!(menu.selected, 3);
    }

    #[test]
    fn popup_menu_up_navigation() {
        let mut menu = PopupMenu::new(
            vec![
                MenuItem::new("A"),
                MenuItem::separator(),
                MenuItem::new("B"),
                MenuItem::new("C"),
            ],
            (0, 0),
        );
        menu.selected = 3;
        menu.move_up();
        assert_eq!(menu.selected, 2);
        menu.move_up();
        // Should skip separator
        assert_eq!(menu.selected, 0);
    }

    #[test]
    fn popup_menu_select() {
        let mut menu = PopupMenu::new(vec![MenuItem::new("A"), MenuItem::new("B")], (0, 0));
        menu.select();
        assert!(menu.closed);
        assert_eq!(menu.chosen, Some(0));
    }

    #[test]
    fn popup_menu_disabled_item() {
        let mut menu = PopupMenu::new(
            vec![
                MenuItem::new("A"),
                MenuItem::new("B").disabled(),
                MenuItem::new("C"),
            ],
            (0, 0),
        );
        menu.move_down();
        // Should skip disabled
        assert_eq!(menu.selected, 2);
    }

    #[test]
    fn popup_menu_escape() {
        let mut menu = PopupMenu::new(vec![MenuItem::new("A")], (0, 0));
        menu.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(menu.closed);
        assert!(menu.chosen.is_none());
    }
}
