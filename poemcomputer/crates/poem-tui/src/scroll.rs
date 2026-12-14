//! 滚动支持。
//!
//! 提供虚拟滚动、滚动历史和滚动状态管理。

/// 滚动状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollState {
    /// 当前滚动偏移。
    pub scroll_top: f64,
    /// 内容总高度。
    pub scroll_height: f64,
    /// 视口高度。
    pub viewport_height: f64,
    /// 是否启用粘性滚动（自动保持在底部）。
    pub sticky_scroll: bool,
    /// 累积的滚动增量（未应用）。
    pending_delta: f64,
    /// 每帧最大滚动量。
    max_per_frame: f64,
    /// 滚动历史。
    history: Vec<f64>,
    /// 历史索引。
    history_index: usize,
}

impl ScrollState {
    /// 创建滚动状态。
    pub fn new(viewport_height: f64) -> Self {
        Self {
            scroll_top: 0.0,
            scroll_height: 0.0,
            viewport_height,
            sticky_scroll: false,
            pending_delta: 0.0,
            max_per_frame: 5.0,
            history: vec![0.0],
            history_index: 0,
        }
    }

    /// 设置内容高度。
    pub fn set_scroll_height(&mut self, height: f64) {
        self.scroll_height = height;
        if self.sticky_scroll && self.is_at_bottom() {
            self.scroll_to_bottom();
        }
    }

    /// 设置视口高度。
    pub fn set_viewport_height(&mut self, height: f64) {
        self.viewport_height = height;
    }

    /// 向上滚动。
    pub fn scroll_up(&mut self, delta: f64) {
        self.pending_delta -= delta;
    }

    /// 向下滚动。
    pub fn scroll_down(&mut self, delta: f64) {
        self.pending_delta += delta;
    }

    /// 滚动到指定位置。
    pub fn scroll_to(&mut self, top: f64) {
        self.scroll_top = top.clamp(0.0, self.max_scroll_top());
        self.record_history();
    }

    /// 滚动到底部。
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_top = self.max_scroll_top();
        self.record_history();
    }

    /// 滚动到顶部。
    pub fn scroll_to_top(&mut self) {
        self.scroll_top = 0.0;
        self.record_history();
    }

    /// 滚动到指定元素位置。
    pub fn scroll_to_element(&mut self, element_top: f64, element_height: f64) {
        let bottom = element_top + element_height;
        if element_top < self.scroll_top {
            self.scroll_to(element_top);
        } else if bottom > self.scroll_top + self.viewport_height {
            self.scroll_to(bottom - self.viewport_height);
        }
    }

    /// 应用累积的滚动增量（每帧调用一次）。
    pub fn drain_pending(&mut self) {
        if self.pending_delta == 0.0 {
            return;
        }
        let delta = self
            .pending_delta
            .clamp(-self.max_per_frame, self.max_per_frame);
        self.scroll_top = (self.scroll_top + delta).clamp(0.0, self.max_scroll_top());
        self.pending_delta -= delta;
        self.record_history();
    }

    /// 最大滚动偏移。
    pub fn max_scroll_top(&self) -> f64 {
        (self.scroll_height - self.viewport_height).max(0.0)
    }

    /// 是否在底部。
    pub fn is_at_bottom(&self) -> bool {
        self.scroll_top >= self.max_scroll_top() - 1.0
    }

    /// 是否在顶部。
    pub fn is_at_top(&self) -> bool {
        self.scroll_top <= 0.0
    }

    /// 回退到上一个滚动位置。
    pub fn history_back(&mut self) -> bool {
        if self.history_index > 0 {
            self.history_index -= 1;
            self.scroll_top = self.history[self.history_index];
            true
        } else {
            false
        }
    }

    /// 前进到下一个滚动位置。
    pub fn history_forward(&mut self) -> bool {
        if self.history_index < self.history.len() - 1 {
            self.history_index += 1;
            self.scroll_top = self.history[self.history_index];
            true
        } else {
            false
        }
    }

    fn record_history(&mut self) {
        // 避免重复记录相同位置
        if self.history.last() == Some(&self.scroll_top) {
            return;
        }
        // 截断前进历史
        self.history.truncate(self.history_index + 1);
        self.history.push(self.scroll_top);
        self.history_index = self.history.len() - 1;
    }
}

/// 虚拟列表滚动。
///
/// 对齐 Ink 的虚拟滚动，只渲染可见区域的子节点。
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualScroll {
    /// 可见项起始索引。
    pub offset: usize,
    /// 可见项数量。
    pub visible_count: usize,
    /// 总项数。
    pub total_count: usize,
}

impl VirtualScroll {
    /// 创建虚拟滚动。
    pub fn new(visible_count: usize, total_count: usize) -> Self {
        Self {
            offset: 0,
            visible_count,
            total_count,
        }
    }

    /// 获取可见范围。
    pub fn visible_range(&self) -> (usize, usize) {
        let start = self.offset;
        let end = (self.offset + self.visible_count).min(self.total_count);
        (start, end)
    }

    /// 向上滚动。
    pub fn scroll_up(&mut self, amount: usize) {
        self.offset = self.offset.saturating_sub(amount);
    }

    /// 向下滚动。
    pub fn scroll_down(&mut self, amount: usize) {
        let max_offset = self.total_count.saturating_sub(self.visible_count);
        self.offset = (self.offset + amount).min(max_offset);
    }

    /// 滚动到指定项。
    pub fn scroll_to(&mut self, index: usize) {
        let max_offset = self.total_count.saturating_sub(self.visible_count);
        self.offset = index.min(max_offset);
    }

    /// 确保指定项可见。
    pub fn ensure_visible(&mut self, index: usize) {
        let (start, end) = self.visible_range();
        if index < start {
            self.scroll_to(index);
        } else if index >= end {
            self.scroll_to(index.saturating_sub(self.visible_count) + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_state_basic() {
        let mut scroll = ScrollState::new(10.0);
        scroll.set_scroll_height(100.0);
        scroll.scroll_down(5.0);
        scroll.drain_pending();
        assert_eq!(scroll.scroll_top, 5.0);
    }

    #[test]
    fn scroll_state_clamp() {
        let mut scroll = ScrollState::new(10.0);
        scroll.set_scroll_height(50.0);
        scroll.scroll_down(100.0);
        // drain_pending applies max_per_frame (5.0) at a time, so call multiple times
        for _ in 0..25 {
            scroll.drain_pending();
        }
        assert_eq!(scroll.scroll_top, 40.0);
    }

    #[test]
    fn scroll_state_to_element() {
        let mut scroll = ScrollState::new(10.0);
        scroll.set_scroll_height(100.0);
        scroll.scroll_to_element(50.0, 5.0);
        assert_eq!(scroll.scroll_top, 45.0);
    }

    #[test]
    fn scroll_state_history() {
        let mut scroll = ScrollState::new(10.0);
        scroll.set_scroll_height(100.0);
        scroll.scroll_to(10.0);
        scroll.scroll_to(20.0);
        scroll.history_back();
        assert_eq!(scroll.scroll_top, 10.0);
        scroll.history_forward();
        assert_eq!(scroll.scroll_top, 20.0);
    }

    #[test]
    fn virtual_scroll_visible_range() {
        let mut vs = VirtualScroll::new(3, 10);
        assert_eq!(vs.visible_range(), (0, 3));
        vs.scroll_down(2);
        assert_eq!(vs.visible_range(), (2, 5));
    }

    #[test]
    fn virtual_scroll_ensure_visible() {
        let mut vs = VirtualScroll::new(3, 10);
        vs.ensure_visible(7);
        assert_eq!(vs.visible_range(), (5, 8));
    }
}
