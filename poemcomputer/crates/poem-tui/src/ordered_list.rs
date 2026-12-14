//! 有序列表组件。
//!
//! 提供带序号的列表渲染。

use crate::{TextStyle, TuiColor, UiNode};

/// 有序列表项。
#[derive(Debug, Clone, PartialEq)]
pub struct OrderedListItem {
    /// 内容。
    pub content: String,
    /// 子项。
    pub children: Vec<OrderedListItem>,
    /// 是否选中。
    pub selected: bool,
}

impl OrderedListItem {
    /// 创建列表项。
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            children: Vec::new(),
            selected: false,
        }
    }

    /// 添加子项。
    pub fn with_child(mut self, child: OrderedListItem) -> Self {
        self.children.push(child);
        self
    }
}

/// 有序列表。
#[derive(Debug, Clone, PartialEq)]
pub struct OrderedList {
    /// 列表项。
    pub items: Vec<OrderedListItem>,
    /// 缩进级别。
    pub indent: usize,
    /// 起始编号。
    pub start: usize,
}

impl OrderedList {
    /// 创建有序列表。
    pub fn new(items: Vec<OrderedListItem>) -> Self {
        Self {
            items,
            indent: 0,
            start: 1,
        }
    }

    /// 设置起始编号。
    pub fn with_start(mut self, start: usize) -> Self {
        self.start = start;
        self
    }

    /// 渲染列表。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        self.render_items(&self.items, self.indent, self.start, &mut rows);
        UiNode::column(rows)
    }

    fn render_items(
        &self,
        items: &[OrderedListItem],
        indent: usize,
        start: usize,
        rows: &mut Vec<UiNode>,
    ) {
        for (i, item) in items.iter().enumerate() {
            let number = start + i;
            let prefix = format!("{}{}. ", "  ".repeat(indent), number);
            let style = if item.selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(&prefix, TextStyle::dim()),
                UiNode::styled_text(&item.content, style),
            ]));

            if !item.children.is_empty() {
                self.render_items(&item.children, indent + 1, 1, rows);
            }
        }
    }
}

/// 无序列表项。
#[derive(Debug, Clone, PartialEq)]
pub struct UnorderedListItem {
    /// 内容。
    pub content: String,
    /// 子项。
    pub children: Vec<UnorderedListItem>,
    /// 项目符号。
    pub bullet: &'static str,
}

impl UnorderedListItem {
    /// 创建列表项。
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            children: Vec::new(),
            bullet: "•",
        }
    }

    /// 设置项目符号。
    pub fn with_bullet(mut self, bullet: &'static str) -> Self {
        self.bullet = bullet;
        self
    }
}

/// 无序列表。
#[derive(Debug, Clone, PartialEq)]
pub struct UnorderedList {
    /// 列表项。
    pub items: Vec<UnorderedListItem>,
    /// 缩进级别。
    pub indent: usize,
}

impl UnorderedList {
    /// 创建无序列表。
    pub fn new(items: Vec<UnorderedListItem>) -> Self {
        Self { items, indent: 0 }
    }

    /// 渲染列表。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        self.render_items(&self.items, self.indent, &mut rows);
        UiNode::column(rows)
    }

    fn render_items(&self, items: &[UnorderedListItem], indent: usize, rows: &mut Vec<UiNode>) {
        for item in items {
            let prefix = format!("{}{} ", "  ".repeat(indent), item.bullet);
            rows.push(UiNode::row(vec![
                UiNode::styled_text(&prefix, TextStyle::dim()),
                UiNode::styled_text(&item.content, TextStyle::default()),
            ]));

            if !item.children.is_empty() {
                self.render_items(&item.children, indent + 1, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_list_basic() {
        let list = OrderedList::new(vec![
            OrderedListItem::new("First"),
            OrderedListItem::new("Second"),
            OrderedListItem::new("Third"),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("1."));
        assert!(output.contains("2."));
        assert!(output.contains("3."));
    }

    #[test]
    fn ordered_list_nested() {
        let list = OrderedList::new(vec![
            OrderedListItem::new("Parent").with_child(OrderedListItem::new("Child")),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("Parent"));
        assert!(output.contains("Child"));
    }

    #[test]
    fn ordered_list_start() {
        let list = OrderedList::new(vec![OrderedListItem::new("Item")]).with_start(5);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("5."));
    }

    #[test]
    fn unordered_list_basic() {
        let list = UnorderedList::new(vec![
            UnorderedListItem::new("Item A"),
            UnorderedListItem::new("Item B"),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("•"));
        assert!(output.contains("Item A"));
    }

    #[test]
    fn unordered_list_custom_bullet() {
        let list = UnorderedList::new(vec![UnorderedListItem::new("Check").with_bullet("✓")]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("✓"));
    }

    #[test]
    fn ordered_list_selected() {
        let mut item = OrderedListItem::new("Selected");
        item.selected = true;
        let list = OrderedList::new(vec![item]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&list.render());
        assert!(output.contains("Selected"));
    }
}
