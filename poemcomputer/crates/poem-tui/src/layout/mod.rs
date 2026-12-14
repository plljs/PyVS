//! Flexbox 布局引擎。
//!
//! 纯 Rust 实现的 Flexbox 布局计算，对标 Ink 的 yoga-layout 绑定。
//! 支持主轴/交叉轴对齐、换行、绝对定位、边框和间隙。

pub mod node;
pub mod style;

pub use node::{ComputedLayout, LayoutMeasureFunc, LayoutNode};
pub use style::LayoutStyle;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{AlignItems, Direction, JustifyContent};

    #[test]
    fn simple_column_layout() {
        let mut root = LayoutNode::new_container(Direction::Column);
        root.set_width(80.0);
        root.set_height(24.0);

        let child1 = LayoutNode::new_container(Direction::Column);
        let child2 = LayoutNode::new_container(Direction::Column);
        root.add_child(child1);
        root.add_child(child2);

        root.calculate_layout(80.0, 24.0);

        let c1 = root.child(0).unwrap().computed();
        let c2 = root.child(1).unwrap().computed();
        assert_eq!(c1.top, 0.0);
        assert_eq!(c2.top, c1.height);
    }

    #[test]
    fn simple_row_layout() {
        let mut root = LayoutNode::new_container(Direction::Row);
        root.set_width(80.0);
        root.set_height(24.0);

        let mut child1 = LayoutNode::new_container(Direction::Column);
        child1.set_width(40.0);
        let mut child2 = LayoutNode::new_container(Direction::Column);
        child2.set_width(40.0);
        root.add_child(child1);
        root.add_child(child2);

        root.calculate_layout(80.0, 24.0);

        let c1 = root.child(0).unwrap().computed();
        let c2 = root.child(1).unwrap().computed();
        assert_eq!(c1.left, 0.0);
        assert_eq!(c2.left, 40.0);
    }

    #[test]
    fn flex_grow_fills_space() {
        let mut root = LayoutNode::new_container(Direction::Row);
        root.set_width(100.0);
        root.set_height(10.0);

        let mut child1 = LayoutNode::new_container(Direction::Column);
        child1.set_width(20.0);
        let mut child2 = LayoutNode::new_container(Direction::Column);
        child2.set_flex_grow(1.0);
        let mut child3 = LayoutNode::new_container(Direction::Column);
        child3.set_width(20.0);

        root.add_child(child1);
        root.add_child(child2);
        root.add_child(child3);

        root.calculate_layout(100.0, 10.0);

        let c2 = root.child(1).unwrap().computed();
        assert_eq!(c2.width, 60.0);
    }

    #[test]
    fn flex_wrap_creates_multiple_lines() {
        let mut root = LayoutNode::new_container(Direction::Row);
        root.set_width(50.0);
        root.set_height(24.0);
        root.set_flex_wrap(crate::core::FlexWrap::Wrap);

        for _ in 0..3 {
            let mut child = LayoutNode::new_container(Direction::Column);
            child.set_width(20.0);
            child.set_height(5.0);
            root.add_child(child);
        }

        root.calculate_layout(50.0, 24.0);

        let c3 = root.child(2).unwrap().computed();
        assert_eq!(c3.top, 5.0);
    }

    #[test]
    fn justify_content_center() {
        let mut root = LayoutNode::new_container(Direction::Row);
        root.set_width(100.0);
        root.set_height(10.0);
        root.set_justify_content(JustifyContent::Center);

        let mut child = LayoutNode::new_container(Direction::Column);
        child.set_width(20.0);
        root.add_child(child);

        root.calculate_layout(100.0, 10.0);

        let c = root.child(0).unwrap().computed();
        assert_eq!(c.left, 40.0);
    }

    #[test]
    fn align_items_center() {
        let mut root = LayoutNode::new_container(Direction::Row);
        root.set_width(100.0);
        root.set_height(20.0);
        root.set_align_items(AlignItems::Center);

        let mut child = LayoutNode::new_container(Direction::Column);
        child.set_height(6.0);
        root.add_child(child);

        root.calculate_layout(100.0, 20.0);

        let c = root.child(0).unwrap().computed();
        assert_eq!(c.top, 7.0);
    }

    #[test]
    fn measure_func_text_node() {
        let mut root = LayoutNode::new_container(Direction::Column);
        root.set_width(80.0);
        root.set_height(24.0);

        let text_node = LayoutNode::new_measured(|_width, _mode| (10.0, 1.0));
        root.add_child(text_node);

        root.calculate_layout(80.0, 24.0);

        let t = root.child(0).unwrap().computed();
        assert_eq!(t.width, 10.0);
        assert_eq!(t.height, 1.0);
    }

    #[test]
    fn margin_and_padding() {
        let mut root = LayoutNode::new_container(Direction::Column);
        root.set_width(80.0);
        root.set_height(24.0);

        let mut child = LayoutNode::new_container(Direction::Column);
        child.set_margin_top(2.0);
        child.set_margin_left(4.0);
        child.set_padding_top(1.0);
        child.set_padding_left(1.0);
        root.add_child(child);

        root.calculate_layout(80.0, 24.0);

        let c = root.child(0).unwrap().computed();
        assert_eq!(c.top, 2.0);
        assert_eq!(c.left, 4.0);
    }

    #[test]
    fn absolute_positioning() {
        let mut root = LayoutNode::new_container(Direction::Column);
        root.set_width(80.0);
        root.set_height(24.0);

        let mut child = LayoutNode::new_container(Direction::Column);
        child.set_position_type(crate::core::PositionType::Absolute);
        child.set_position_top(5.0);
        child.set_position_left(10.0);
        child.set_width(20.0);
        child.set_height(5.0);
        root.add_child(child);

        root.calculate_layout(80.0, 24.0);

        let c = root.child(0).unwrap().computed();
        assert_eq!(c.top, 5.0);
        assert_eq!(c.left, 10.0);
    }

    #[test]
    fn min_max_dimensions() {
        let mut root = LayoutNode::new_container(Direction::Column);
        root.set_width(80.0);
        root.set_height(24.0);

        let mut child = LayoutNode::new_container(Direction::Column);
        child.set_width(200.0);
        child.set_max_width(50.0);
        child.set_min_width(10.0);
        root.add_child(child);

        root.calculate_layout(80.0, 24.0);

        let c = root.child(0).unwrap().computed();
        assert_eq!(c.width, 50.0);
    }
}
