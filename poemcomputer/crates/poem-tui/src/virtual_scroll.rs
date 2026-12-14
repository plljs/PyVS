//! 虚拟滚动组件。
//!
//! 提供高效的大列表渲染，只渲染可见区域的元素。

use crate::{TextStyle, TuiColor, UiNode};

/// 虚拟滚动状态。
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualScrollState {
    /// 总项目数。
    pub total_items: usize,
    /// 每项的估计高度（行数）。
    pub item_height: usize,
    /// 可见区域高度（行数）。
    pub visible_height: usize,
    /// 滚动偏移（像素/行）。
    pub scroll_offset: usize,
    /// 选中的项目索引。
    pub selected: usize,
    /// 是否自动滚动到底部。
    pub auto_scroll: bool,
}

impl VirtualScrollState {
    /// 创建虚拟滚动状态。
    pub fn new(total_items: usize, visible_height: usize) -> Self {
        Self {
            total_items,
            item_height: 1,
            visible_height,
            scroll_offset: 0,
            selected: 0,
            auto_scroll: false,
        }
    }

    /// 设置项目高度。
    pub fn with_item_height(mut self, height: usize) -> Self {
        self.item_height = height.max(1);
        self
    }

    /// 设置自动滚动。
    pub fn with_auto_scroll(mut self, auto: bool) -> Self {
        self.auto_scroll = auto;
        self
    }

    /// 更新总项目数。
    pub fn set_total(&mut self, total: usize) {
        self.total_items = total;
        if self.auto_scroll {
            self.scroll_to_bottom();
        } else {
            self.clamp_selected();
        }
    }

    /// 获取第一个可见项目的索引。
    pub fn first_visible(&self) -> usize {
        self.scroll_offset / self.item_height
    }

    /// 获取最后一个可见项目的索引。
    pub fn last_visible(&self) -> usize {
        let last = self.first_visible() + self.visible_height / self.item_height;
        last.min(self.total_items.saturating_sub(1))
    }

    /// 获取可见项目范围。
    pub fn visible_range(&self) -> (usize, usize) {
        (self.first_visible(), self.last_visible())
    }

    /// 滚动到底部。
    pub fn scroll_to_bottom(&mut self) {
        if self.total_items > 0 {
            let max_offset =
                (self.total_items * self.item_height).saturating_sub(self.visible_height);
            self.scroll_offset = max_offset;
            self.selected = self.total_items - 1;
        }
    }

    /// 滚动到顶部。
    pub fn scroll_to_top(&mut self) {
        self.scroll_offset = 0;
        self.selected = 0;
    }

    /// 滚动到指定项目。
    pub fn scroll_to(&mut self, index: usize) {
        let index = index.min(self.total_items.saturating_sub(1));
        self.selected = index;

        // 确保选中项在可见区域内
        let item_top = index * self.item_height;
        let item_bottom = item_top + self.item_height;

        if item_top < self.scroll_offset {
            self.scroll_offset = item_top;
        } else if item_bottom > self.scroll_offset + self.visible_height {
            self.scroll_offset = item_bottom.saturating_sub(self.visible_height);
        }
    }

    /// 向上滚动一行。
    pub fn scroll_up(&mut self) {
        self.scroll_offset = self.scroll_offset.saturating_sub(1);
    }

    /// 向下滚动一行。
    pub fn scroll_down(&mut self) {
        let max_offset = (self.total_items * self.item_height).saturating_sub(self.visible_height);
        if self.scroll_offset < max_offset {
            self.scroll_offset += 1;
        }
    }

    /// 向上翻页。
    pub fn page_up(&mut self) {
        self.scroll_offset = self.scroll_offset.saturating_sub(self.visible_height);
        self.selected = self.first_visible();
    }

    /// 向下翻页。
    pub fn page_down(&mut self) {
        let max_offset = (self.total_items * self.item_height).saturating_sub(self.visible_height);
        self.scroll_offset = (self.scroll_offset + self.visible_height).min(max_offset);
        self.selected = self.last_visible();
    }

    /// 选中上一项。
    pub fn select_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.scroll_to(self.selected);
        }
    }

    /// 选中下一项。
    pub fn select_down(&mut self) {
        if self.selected + 1 < self.total_items {
            self.selected += 1;
            self.scroll_to(self.selected);
        }
    }

    /// 限制选中索引在有效范围内。
    fn clamp_selected(&mut self) {
        if self.total_items == 0 {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.total_items - 1);
        }
    }

    /// 是否可以向上滚动。
    pub fn can_scroll_up(&self) -> bool {
        self.scroll_offset > 0
    }

    /// 是否可以向下滚动。
    pub fn can_scroll_down(&self) -> bool {
        let max_offset = (self.total_items * self.item_height).saturating_sub(self.visible_height);
        self.scroll_offset < max_offset
    }

    /// 滚动百分比。
    pub fn scroll_percentage(&self) -> f64 {
        if self.total_items == 0 {
            return 0.0;
        }
        let max_offset = (self.total_items * self.item_height).saturating_sub(self.visible_height);
        if max_offset == 0 {
            100.0
        } else {
            (self.scroll_offset as f64 / max_offset as f64) * 100.0
        }
    }

    /// 渲染滚动条。
    pub fn render_scrollbar(&self) -> UiNode {
        if self.total_items == 0 || self.total_items * self.item_height <= self.visible_height {
            return UiNode::EmptyLine;
        }

        let bar_height = self.visible_height.min(10);
        let total_content_height = self.total_items * self.item_height;
        let thumb_size = ((self.visible_height as f64 / total_content_height as f64)
            * bar_height as f64)
            .max(1.0) as usize;
        let thumb_pos = ((self.scroll_offset as f64
            / total_content_height
                .saturating_sub(self.visible_height)
                .max(1) as f64)
            * (bar_height - thumb_size) as f64) as usize;

        let mut lines = Vec::new();
        for i in 0..bar_height {
            if i >= thumb_pos && i < thumb_pos + thumb_size {
                lines.push(UiNode::styled_text(
                    "█",
                    TextStyle::color(TuiColor::Suggestion),
                ));
            } else {
                lines.push(UiNode::styled_text("░", TextStyle::dim()));
            }
        }

        UiNode::column(lines)
    }

    /// 渲染滚动信息。
    pub fn render_info(&self) -> UiNode {
        if self.total_items == 0 {
            return UiNode::styled_text(poem_i18n::t("tui.text.6c351c116cc7"), TextStyle::dim());
        }

        let (first, last) = self.visible_range();
        UiNode::styled_text(
            format!(
                "{}-{}/{} ({:.0}%)",
                first + 1,
                last + 1,
                self.total_items,
                self.scroll_percentage()
            ),
            TextStyle::dim(),
        )
    }
}

/// 处理虚拟滚动按键。
pub fn handle_scroll_key(state: &mut VirtualScrollState, event: &crate::KeyEvent) -> bool {
    match event.code {
        crate::KeyCode::Up => {
            state.select_up();
            true
        }
        crate::KeyCode::Down => {
            state.select_down();
            true
        }
        crate::KeyCode::PageUp => {
            state.page_up();
            true
        }
        crate::KeyCode::PageDown => {
            state.page_down();
            true
        }
        crate::KeyCode::Home => {
            state.scroll_to_top();
            true
        }
        crate::KeyCode::End => {
            state.scroll_to_bottom();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_scroll_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualScrollState::new(100, 10);
        assert_eq!(state.total_items, 100);
        assert_eq!(state.visible_height, 10);
        assert_eq!(state.scroll_offset, 0);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn virtual_scroll_visible_range() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualScrollState::new(100, 10);
        let (first, last) = state.visible_range();
        assert_eq!(first, 0);
        // visible_height=10, item_height=1, so 10 items visible (indices 0..10)
        assert_eq!(last, 10);
    }

    #[test]
    fn virtual_scroll_down() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.scroll_down();
        assert_eq!(state.scroll_offset, 1);
        state.scroll_down();
        assert_eq!(state.scroll_offset, 2);
    }

    #[test]
    fn virtual_scroll_up() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.scroll_offset = 5;
        state.scroll_up();
        assert_eq!(state.scroll_offset, 4);
        state.scroll_up();
        assert_eq!(state.scroll_offset, 3);
    }

    #[test]
    fn virtual_scroll_page() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.page_down();
        assert_eq!(state.scroll_offset, 10);
        state.page_up();
        assert_eq!(state.scroll_offset, 0);
    }

    #[test]
    fn virtual_scroll_to_bottom() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.scroll_to_bottom();
        assert_eq!(state.scroll_offset, 90);
        assert_eq!(state.selected, 99);
    }

    #[test]
    fn virtual_scroll_to_top() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.scroll_offset = 50;
        state.selected = 50;
        state.scroll_to_top();
        assert_eq!(state.scroll_offset, 0);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn virtual_scroll_select() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.select_down();
        assert_eq!(state.selected, 1);
        state.select_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn virtual_scroll_select_auto_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.selected = 99;
        state.scroll_to(99);
        assert!(state.scroll_offset > 0);
    }

    #[test]
    fn virtual_scroll_percentage() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        assert_eq!(state.scroll_percentage(), 0.0);
        state.scroll_to_bottom();
        assert!((state.scroll_percentage() - 100.0).abs() < 0.01);
    }

    #[test]
    fn virtual_scroll_can_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualScrollState::new(100, 10);
        assert!(!state.can_scroll_up());
        assert!(state.can_scroll_down());

        let state = VirtualScrollState::new(5, 10);
        assert!(!state.can_scroll_up());
        assert!(!state.can_scroll_down());
    }

    #[test]
    fn virtual_scroll_set_total() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        state.scroll_to_bottom();
        state.set_total(50);
        assert_eq!(state.total_items, 50);
    }

    #[test]
    fn virtual_scroll_auto_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(10, 5).with_auto_scroll(true);
        state.set_total(20);
        assert!(state.scroll_offset > 0);
    }

    #[test]
    fn virtual_scroll_render_info() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualScrollState::new(100, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_info());
        // first_visible=0, last_visible=10, so display is "1-11/100"
        assert!(output.contains("1-11/100"));
    }

    #[test]
    fn virtual_scroll_render_scrollbar() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualScrollState::new(100, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(5, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_scrollbar());
        assert!(!output.trim().is_empty());
    }

    #[test]
    fn handle_scroll_key_works() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualScrollState::new(100, 10);
        let event = crate::KeyEvent::plain(crate::KeyCode::Down);
        assert!(handle_scroll_key(&mut state, &event));
        assert_eq!(state.selected, 1);
    }
}
