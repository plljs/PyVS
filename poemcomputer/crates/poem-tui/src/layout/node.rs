//! 布局节点和 Flexbox 计算引擎。
//!
//! 纯 Rust 实现的 Flexbox 布局，对标 yoga-layout。
//! 支持 measure 函数、flex grow/shrink、换行、绝对定位。

use super::style::{Dimension, EdgeValues, LayoutStyle};
use crate::core::{
    AlignItems, Direction, DisplayMode, FlexWrap, JustifyContent, LayoutEdge, LayoutGutter,
    MeasureMode, Overflow, PositionType,
};

/// 文本测量函数类型。
///
/// 参数是约束宽度和测量模式；返回值是 (宽度, 高度)。
pub type LayoutMeasureFunc = Box<dyn Fn(f64, MeasureMode) -> (f64, f64)>;

/// 计算后的布局结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputedLayout {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub margin_top: f64,
    pub margin_right: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub padding_top: f64,
    pub padding_right: f64,
    pub padding_bottom: f64,
    pub padding_left: f64,
    pub border_top: f64,
    pub border_right: f64,
    pub border_bottom: f64,
    pub border_left: f64,
}

impl Default for ComputedLayout {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            width: 0.0,
            height: 0.0,
            margin_top: 0.0,
            margin_right: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            padding_top: 0.0,
            padding_right: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            border_top: 0.0,
            border_right: 0.0,
            border_bottom: 0.0,
            border_left: 0.0,
        }
    }
}

/// 布局节点。
///
/// 构成布局树的基本单元。每个节点有一个样式、可选的测量函数和子节点列表。
pub struct LayoutNode {
    style: LayoutStyle,
    computed: ComputedLayout,
    measure_func: Option<LayoutMeasureFunc>,
    children: Vec<LayoutNode>,
    dirty: bool,
}

impl std::fmt::Debug for LayoutNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutNode")
            .field("style", &self.style)
            .field("computed", &self.computed)
            .field("measure_func", &self.measure_func.is_some())
            .field("children", &self.children)
            .field("dirty", &self.dirty)
            .finish()
    }
}

impl LayoutNode {
    /// 创建容器节点（Direction::Column 默认）。
    pub fn new_container(direction: Direction) -> Self {
        Self {
            style: LayoutStyle {
                flex_direction: direction,
                ..LayoutStyle::default()
            },
            computed: ComputedLayout::default(),
            measure_func: None,
            children: Vec::new(),
            dirty: true,
        }
    }

    /// 创建带测量函数的叶子节点。
    pub fn new_measured<F>(measure: F) -> Self
    where
        F: Fn(f64, MeasureMode) -> (f64, f64) + 'static,
    {
        Self {
            style: LayoutStyle::default(),
            computed: ComputedLayout::default(),
            measure_func: Some(Box::new(measure)),
            children: Vec::new(),
            dirty: true,
        }
    }

    /// 添加子节点。
    pub fn add_child(&mut self, child: LayoutNode) {
        self.children.push(child);
        self.dirty = true;
    }

    /// 获取子节点引用。
    pub fn child(&self, index: usize) -> Option<&LayoutNode> {
        self.children.get(index)
    }

    /// 获取子节点数量。
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// 获取计算后的布局。
    pub fn computed(&self) -> &ComputedLayout {
        &self.computed
    }

    /// 标记为脏（需要重新计算）。
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    // ── 样式设置器 ──

    pub fn set_width(&mut self, value: f64) {
        self.style.width = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_width_percent(&mut self, value: f64) {
        self.style.width = Dimension::Percent(value);
        self.dirty = true;
    }

    pub fn set_height(&mut self, value: f64) {
        self.style.height = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_height_percent(&mut self, value: f64) {
        self.style.height = Dimension::Percent(value);
        self.dirty = true;
    }

    pub fn set_min_width(&mut self, value: f64) {
        self.style.min_width = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_max_width(&mut self, value: f64) {
        self.style.max_width = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_min_height(&mut self, value: f64) {
        self.style.min_height = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_max_height(&mut self, value: f64) {
        self.style.max_height = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_flex_grow(&mut self, value: f64) {
        self.style.flex_grow = value;
        self.dirty = true;
    }

    pub fn set_flex_shrink(&mut self, value: f64) {
        self.style.flex_shrink = value;
        self.dirty = true;
    }

    pub fn set_flex_wrap(&mut self, wrap: FlexWrap) {
        self.style.flex_wrap = wrap;
        self.dirty = true;
    }

    pub fn set_justify_content(&mut self, justify: JustifyContent) {
        self.style.justify_content = justify;
        self.dirty = true;
    }

    pub fn set_align_items(&mut self, align: AlignItems) {
        self.style.align_items = align;
        self.dirty = true;
    }

    pub fn set_align_self(&mut self, align: AlignItems) {
        self.style.align_self = align;
        self.dirty = true;
    }

    pub fn set_margin_top(&mut self, value: f64) {
        self.style.margin.top = Some(value);
        self.dirty = true;
    }

    pub fn set_margin_left(&mut self, value: f64) {
        self.style.margin.left = Some(value);
        self.dirty = true;
    }

    pub fn set_margin_right(&mut self, value: f64) {
        self.style.margin.right = Some(value);
        self.dirty = true;
    }

    pub fn set_margin_bottom(&mut self, value: f64) {
        self.style.margin.bottom = Some(value);
        self.dirty = true;
    }

    pub fn set_margin(&mut self, edge: LayoutEdge, value: f64) {
        match edge {
            LayoutEdge::All => self.style.margin = EdgeValues::all(value),
            LayoutEdge::Horizontal => {
                self.style.margin.left = Some(value);
                self.style.margin.right = Some(value);
            }
            LayoutEdge::Vertical => {
                self.style.margin.top = Some(value);
                self.style.margin.bottom = Some(value);
            }
            LayoutEdge::Left => self.style.margin.left = Some(value),
            LayoutEdge::Right => self.style.margin.right = Some(value),
            LayoutEdge::Top => self.style.margin.top = Some(value),
            LayoutEdge::Bottom => self.style.margin.bottom = Some(value),
        }
        self.dirty = true;
    }

    pub fn set_padding(&mut self, edge: LayoutEdge, value: f64) {
        match edge {
            LayoutEdge::All => self.style.padding = EdgeValues::all(value),
            LayoutEdge::Horizontal => {
                self.style.padding.left = Some(value);
                self.style.padding.right = Some(value);
            }
            LayoutEdge::Vertical => {
                self.style.padding.top = Some(value);
                self.style.padding.bottom = Some(value);
            }
            LayoutEdge::Left => self.style.padding.left = Some(value),
            LayoutEdge::Right => self.style.padding.right = Some(value),
            LayoutEdge::Top => self.style.padding.top = Some(value),
            LayoutEdge::Bottom => self.style.padding.bottom = Some(value),
        }
        self.dirty = true;
    }

    pub fn set_padding_top(&mut self, value: f64) {
        self.style.padding.top = Some(value);
        self.dirty = true;
    }

    pub fn set_padding_left(&mut self, value: f64) {
        self.style.padding.left = Some(value);
        self.dirty = true;
    }

    pub fn set_padding_right(&mut self, value: f64) {
        self.style.padding.right = Some(value);
        self.dirty = true;
    }

    pub fn set_padding_bottom(&mut self, value: f64) {
        self.style.padding.bottom = Some(value);
        self.dirty = true;
    }

    pub fn set_border(&mut self, edge: LayoutEdge, value: f64) {
        match edge {
            LayoutEdge::All => self.style.border = EdgeValues::all(value),
            LayoutEdge::Horizontal => {
                self.style.border.left = Some(value);
                self.style.border.right = Some(value);
            }
            LayoutEdge::Vertical => {
                self.style.border.top = Some(value);
                self.style.border.bottom = Some(value);
            }
            LayoutEdge::Left => self.style.border.left = Some(value),
            LayoutEdge::Right => self.style.border.right = Some(value),
            LayoutEdge::Top => self.style.border.top = Some(value),
            LayoutEdge::Bottom => self.style.border.bottom = Some(value),
        }
        self.dirty = true;
    }

    pub fn set_gap(&mut self, gutter: LayoutGutter, value: f64) {
        match gutter {
            LayoutGutter::All => {
                self.style.gap.row = Some(value);
                self.style.gap.column = Some(value);
            }
            LayoutGutter::Row => self.style.gap.row = Some(value),
            LayoutGutter::Column => self.style.gap.column = Some(value),
        }
        self.dirty = true;
    }

    pub fn set_position_type(&mut self, pt: PositionType) {
        self.style.position_type = pt;
        self.dirty = true;
    }

    pub fn set_position_top(&mut self, value: f64) {
        self.style.position_top = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_position_left(&mut self, value: f64) {
        self.style.position_left = Dimension::Absolute(value);
        self.dirty = true;
    }

    pub fn set_position(&mut self, edge: LayoutEdge, value: f64) {
        match edge {
            LayoutEdge::Top => self.style.position_top = Dimension::Absolute(value),
            LayoutEdge::Bottom => self.style.position_bottom = Dimension::Absolute(value),
            LayoutEdge::Left => self.style.position_left = Dimension::Absolute(value),
            LayoutEdge::Right => self.style.position_right = Dimension::Absolute(value),
            _ => {}
        }
        self.dirty = true;
    }

    pub fn set_display(&mut self, display: DisplayMode) {
        self.style.display = display;
        self.dirty = true;
    }

    pub fn set_overflow(&mut self, overflow: Overflow) {
        self.style.overflow = overflow;
        self.dirty = true;
    }

    pub fn set_text_wrap(&mut self, tw: crate::core::TextWrap) {
        self.style.text_wrap = tw;
        self.dirty = true;
    }

    // ── 布局计算 ──

    /// 计算布局树。
    ///
    /// `available_width` 和 `available_height` 是根节点可用空间。
    pub fn calculate_layout(&mut self, available_width: f64, available_height: f64) {
        self.resolve_display();
        self.resolve_dimensions(available_width, available_height);
        self.resolve_measure(available_width);
        self.resolve_flex(available_width, available_height);
        self.resolve_absolute();
        self.dirty = false;
    }

    fn resolve_display(&mut self) {
        if self.style.display == DisplayMode::None {
            self.computed.width = 0.0;
            self.computed.height = 0.0;
            return;
        }
        for child in &mut self.children {
            child.resolve_display();
        }
    }

    fn resolve_dimensions(&mut self, available_width: f64, available_height: f64) {
        let style = &self.style;

        // 恢复 margin/border/padding 到 computed
        self.computed.margin_top = style.margin.top_or(0.0);
        self.computed.margin_right = style.margin.right_or(0.0);
        self.computed.margin_bottom = style.margin.bottom_or(0.0);
        self.computed.margin_left = style.margin.left_or(0.0);
        self.computed.padding_top = style.padding.top_or(0.0);
        self.computed.padding_right = style.padding.right_or(0.0);
        self.computed.padding_bottom = style.padding.bottom_or(0.0);
        self.computed.padding_left = style.padding.left_or(0.0);
        self.computed.border_top = style.border.top_or(0.0);
        self.computed.border_right = style.border.right_or(0.0);
        self.computed.border_bottom = style.border.bottom_or(0.0);
        self.computed.border_left = style.border.left_or(0.0);

        // 解析宽度
        self.computed.width = resolve_dimension(
            &style.width,
            available_width
                - self.computed.margin_left
                - self.computed.margin_right
                - self.computed.border_left
                - self.computed.border_right,
        );

        // 解析高度
        self.computed.height = resolve_dimension(
            &style.height,
            available_height
                - self.computed.margin_top
                - self.computed.margin_bottom
                - self.computed.border_top
                - self.computed.border_bottom,
        );

        // 解析 min/max
        let min_w = resolve_dimension_or(&style.min_width, 0.0);
        let max_w = resolve_dimension_or(&style.max_width, f64::INFINITY);
        let min_h = resolve_dimension_or(&style.min_height, 0.0);
        let max_h = resolve_dimension_or(&style.max_height, f64::INFINITY);

        if self.computed.width > 0.0 {
            self.computed.width = self.computed.width.clamp(min_w, max_w);
        }
        if self.computed.height > 0.0 {
            self.computed.height = self.computed.height.clamp(min_h, max_h);
        }

        // 递归子节点
        let inner_w = self.inner_width().max(0.0);
        let inner_h = self.inner_height().max(0.0);
        for child in &mut self.children {
            child.resolve_dimensions(inner_w, inner_h);
        }
    }

    fn resolve_measure(&mut self, _available_width: f64) {
        if let Some(ref measure) = self.measure_func {
            let (w, h) = measure(self.computed.width, MeasureMode::Undefined);
            if self.computed.width <= 0.0 {
                self.computed.width = w;
            }
            if self.computed.height <= 0.0 {
                self.computed.height = h;
            }
        }
        let inner_width = self.inner_width().max(0.0);
        for child in &mut self.children {
            child.resolve_measure(inner_width);
        }
    }

    fn resolve_flex(&mut self, _available_width: f64, _available_height: f64) {
        if self.style.display == DisplayMode::None {
            return;
        }

        let style = &self.style;
        let is_row = matches!(style.flex_direction, Direction::Row | Direction::RowReverse);
        let is_wrap = style.flex_wrap != FlexWrap::NoWrap;
        let is_reverse = matches!(
            style.flex_direction,
            Direction::RowReverse | Direction::ColumnReverse
        );

        let inner_w = self.inner_width().max(0.0);
        let inner_h = self.inner_height().max(0.0);

        // 排除绝对定位子节点
        let mut flex_children: Vec<usize> = Vec::new();
        let mut abs_children: Vec<usize> = Vec::new();
        for i in 0..self.children.len() {
            if self.children[i].style.position_type == PositionType::Absolute {
                abs_children.push(i);
            } else {
                flex_children.push(i);
            }
        }

        // 计算主轴可用空间
        let main_axis_size = if is_row { inner_w } else { inner_h };
        let gap = if is_row {
            style.gap.column_or(0.0)
        } else {
            style.gap.row_or(0.0)
        };

        // 分配固定尺寸，计算 flex 总量
        let mut used_main = 0.0;
        let mut total_flex_grow = 0.0;
        let mut total_flex_shrink = 0.0;

        for &i in &flex_children {
            let child = &self.children[i];
            let child_main = if is_row {
                child.computed.width
            } else {
                child.computed.height
            };
            let child_margin_main = if is_row {
                child.computed.margin_left + child.computed.margin_right
            } else {
                child.computed.margin_top + child.computed.margin_bottom
            };
            let child_border_main = if is_row {
                child.computed.border_left + child.computed.border_right
            } else {
                child.computed.border_top + child.computed.border_bottom
            };

            used_main += child_main + child_margin_main + child_border_main;
            total_flex_grow += child.style.flex_grow;
            total_flex_shrink += child.style.flex_shrink;
        }

        // 加上间隙
        if flex_children.len() > 1 {
            used_main += gap * (flex_children.len() - 1) as f64;
        }

        let remaining = main_axis_size - used_main;

        // 分配 flex grow / shrink
        // 当 flex-wrap 启用时，不执行 shrink（让子元素换行而不是缩小）
        if remaining > 0.0 && total_flex_grow > 0.0 {
            for &i in &flex_children {
                let child = &mut self.children[i];
                if child.style.flex_grow > 0.0 {
                    let share = remaining * child.style.flex_grow / total_flex_grow;
                    if is_row {
                        child.computed.width += share;
                    } else {
                        child.computed.height += share;
                    }
                }
            }
        } else if remaining < 0.0 && total_flex_shrink > 0.0 && !is_wrap {
            let deficit = -remaining;
            for &i in &flex_children {
                let child = &mut self.children[i];
                if child.style.flex_shrink > 0.0 {
                    let share = deficit * child.style.flex_shrink / total_flex_shrink;
                    if is_row {
                        child.computed.width = (child.computed.width - share).max(0.0);
                    } else {
                        child.computed.height = (child.computed.height - share).max(0.0);
                    }
                }
            }
        }

        // 主轴定位（justify-content）
        let mut main_offset = match style.justify_content {
            JustifyContent::FlexStart => 0.0,
            JustifyContent::Center => {
                let total_used = if flex_children.len() > 1 {
                    used_main + gap * (flex_children.len() - 1) as f64
                } else {
                    used_main
                };
                (main_axis_size - total_used) / 2.0
            }
            JustifyContent::FlexEnd => {
                let total_used = if flex_children.len() > 1 {
                    used_main + gap * (flex_children.len() - 1) as f64
                } else {
                    used_main
                };
                main_axis_size - total_used
            }
            JustifyContent::SpaceBetween => 0.0,
            JustifyContent::SpaceAround => {
                if !flex_children.is_empty() {
                    let total_used: f64 = flex_children
                        .iter()
                        .map(|&i| {
                            let c = &self.children[i];
                            let main = if is_row {
                                c.computed.width
                            } else {
                                c.computed.height
                            };
                            let margin = if is_row {
                                c.computed.margin_left + c.computed.margin_right
                            } else {
                                c.computed.margin_top + c.computed.margin_bottom
                            };
                            let border = if is_row {
                                c.computed.border_left + c.computed.border_right
                            } else {
                                c.computed.border_top + c.computed.border_bottom
                            };
                            main + margin + border
                        })
                        .sum();
                    let extra = main_axis_size - total_used;
                    extra / (flex_children.len() * 2) as f64
                } else {
                    0.0
                }
            }
            JustifyContent::SpaceEvenly => {
                let total_used: f64 = flex_children
                    .iter()
                    .map(|&i| {
                        let c = &self.children[i];
                        let main = if is_row {
                            c.computed.width
                        } else {
                            c.computed.height
                        };
                        let margin = if is_row {
                            c.computed.margin_left + c.computed.margin_right
                        } else {
                            c.computed.margin_top + c.computed.margin_bottom
                        };
                        let border = if is_row {
                            c.computed.border_left + c.computed.border_right
                        } else {
                            c.computed.border_top + c.computed.border_bottom
                        };
                        main + margin + border
                    })
                    .sum();
                let extra = main_axis_size - total_used;
                if !flex_children.is_empty() {
                    extra / (flex_children.len() + 1) as f64
                } else {
                    0.0
                }
            }
        };

        // 如果是 SpaceBetween，计算间隔
        let space_between_gap =
            if style.justify_content == JustifyContent::SpaceBetween && flex_children.len() > 1 {
                let total_used: f64 = flex_children
                    .iter()
                    .map(|&i| {
                        let c = &self.children[i];
                        let main = if is_row {
                            c.computed.width
                        } else {
                            c.computed.height
                        };
                        let margin = if is_row {
                            c.computed.margin_left + c.computed.margin_right
                        } else {
                            c.computed.margin_top + c.computed.margin_bottom
                        };
                        let border = if is_row {
                            c.computed.border_left + c.computed.border_right
                        } else {
                            c.computed.border_top + c.computed.border_bottom
                        };
                        main + margin + border
                    })
                    .sum();
                (main_axis_size - total_used) / (flex_children.len() - 1) as f64
            } else {
                0.0
            };

        let range: Vec<usize> = if is_reverse {
            (0..flex_children.len()).rev().collect()
        } else {
            (0..flex_children.len()).collect()
        };

        let mut cross_offset = 0.0;
        let mut line_main_offset = main_offset; // Start with justify-content offset
        let mut line_cross_size = 0.0;

        for (idx, &fi) in range.iter().enumerate() {
            let i = flex_children[fi];
            let child = &mut self.children[i];

            let child_margin_main = if is_row {
                child.computed.margin_left + child.computed.margin_right
            } else {
                child.computed.margin_top + child.computed.margin_bottom
            };
            let child_border_main = if is_row {
                child.computed.border_left + child.computed.border_right
            } else {
                child.computed.border_top + child.computed.border_bottom
            };
            let child_main = if is_row {
                child.computed.width
            } else {
                child.computed.height
            };
            let child_cross = if is_row {
                child.computed.height + child.computed.margin_top + child.computed.margin_bottom
            } else {
                child.computed.width + child.computed.margin_left + child.computed.margin_right
            };

            // 换行处理
            if is_wrap
                && idx > 0
                && line_main_offset + child_main + child_margin_main + child_border_main
                    > main_axis_size
            {
                cross_offset += line_cross_size;
                line_main_offset = main_offset; // Reset to justify-content offset
                line_cross_size = 0.0;
            }

            // 交叉轴对齐
            let cross_size = if is_row { inner_h } else { inner_w };
            let child_cross_size = if is_row {
                child.computed.height
            } else {
                child.computed.width
            };
            let align = if child.style.align_self != AlignItems::Auto {
                child.style.align_self
            } else {
                style.align_items
            };
            let cross_align_offset = match align {
                AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                AlignItems::Center => (cross_size - child_cross_size) / 2.0,
                AlignItems::FlexEnd => cross_size - child_cross_size,
                AlignItems::Auto => 0.0,
            };

            // stretch 时填满交叉轴
            if align == AlignItems::Stretch && child_cross_size == 0.0 {
                if is_row {
                    child.computed.height = cross_size;
                } else {
                    child.computed.width = cross_size;
                }
            }

            if is_row {
                child.computed.left =
                    line_main_offset + child.computed.margin_left + child.computed.border_left;
                child.computed.top = cross_offset
                    + cross_align_offset
                    + child.computed.margin_top
                    + child.computed.border_top;
            } else {
                child.computed.top =
                    line_main_offset + child.computed.margin_top + child.computed.border_top;
                child.computed.left = cross_offset
                    + cross_align_offset
                    + child.computed.margin_left
                    + child.computed.border_left;
            }

            line_main_offset += child_main + child_margin_main + child_border_main;
            line_cross_size = line_cross_size.max(child_cross);
            main_offset = line_main_offset;

            // 间隙处理
            if style.justify_content == JustifyContent::SpaceBetween {
                if idx < flex_children.len() - 1 {
                    main_offset += space_between_gap;
                }
            } else if style.justify_content == JustifyContent::SpaceAround {
                main_offset += main_offset // space around already computed
            } else if style.justify_content == JustifyContent::SpaceEvenly {
                let extra = if !flex_children.is_empty() {
                    let total_used: f64 = flex_children
                        .iter()
                        .map(|&j| {
                            let c = &self.children[j];
                            let main = if is_row {
                                c.computed.width
                            } else {
                                c.computed.height
                            };
                            let margin = if is_row {
                                c.computed.margin_left + c.computed.margin_right
                            } else {
                                c.computed.margin_top + c.computed.margin_bottom
                            };
                            let border = if is_row {
                                c.computed.border_left + c.computed.border_right
                            } else {
                                c.computed.border_top + c.computed.border_bottom
                            };
                            main + margin + border
                        })
                        .sum();
                    (main_axis_size - total_used) / (flex_children.len() + 1) as f64
                } else {
                    0.0
                };
                if idx < flex_children.len() - 1 {
                    main_offset += extra;
                }
            } else if idx < flex_children.len() - 1 {
                main_offset += gap;
            }
        }

        // 递归计算子节点布局
        let child_available_w = self.inner_width().max(0.0);
        let child_available_h = self.inner_height().max(0.0);
        for child in &mut self.children {
            child.resolve_flex(child_available_w, child_available_h);
        }

        // 处理绝对定位子节点
        for &i in &abs_children {
            let child = &mut self.children[i];
            let parent_w = self.computed.width;
            let parent_h = self.computed.height;

            if let Dimension::Absolute(top) = child.style.position_top {
                child.computed.top = top;
            } else if let Dimension::Percent(pct) = child.style.position_top {
                child.computed.top = parent_h * pct / 100.0;
            }

            if let Dimension::Absolute(left) = child.style.position_left {
                child.computed.left = left;
            } else if let Dimension::Percent(pct) = child.style.position_left {
                child.computed.left = parent_w * pct / 100.0;
            }

            if let Dimension::Absolute(bottom) = child.style.position_bottom
                && child.computed.height > 0.0
            {
                child.computed.top = parent_h - child.computed.height - bottom;
            }

            if let Dimension::Absolute(right) = child.style.position_right
                && child.computed.width > 0.0
            {
                child.computed.left = parent_w - child.computed.width - right;
            }

            // 递归
            child.resolve_flex(
                (parent_w - child.computed.left).max(0.0),
                (parent_h - child.computed.top).max(0.0),
            );
        }
    }

    fn resolve_absolute(&mut self) {
        // absolute 子节点已在 resolve_flex 中处理
        for child in &mut self.children {
            child.resolve_absolute();
        }
    }

    fn inner_width(&self) -> f64 {
        self.computed.width
            - self.computed.padding_left
            - self.computed.padding_right
            - self.computed.border_left
            - self.computed.border_right
    }

    fn inner_height(&self) -> f64 {
        self.computed.height
            - self.computed.padding_top
            - self.computed.padding_bottom
            - self.computed.border_top
            - self.computed.border_bottom
    }
}

fn resolve_dimension(dim: &Dimension, available: f64) -> f64 {
    match dim {
        Dimension::Absolute(v) => *v,
        Dimension::Percent(pct) => available * pct / 100.0,
        Dimension::Auto => 0.0,
    }
}

fn resolve_dimension_or(dim: &Dimension, default: f64) -> f64 {
    match dim {
        Dimension::Absolute(v) => *v,
        Dimension::Percent(_) => default,
        Dimension::Auto => default,
    }
}
