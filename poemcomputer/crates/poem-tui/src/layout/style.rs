//! 布局样式类型。
//!
//! 对齐 Ink 的 `Styles` 类型，包含 flex、position、dimension、margin、padding、border、gap、overflow 属性。

use crate::core::{
    AlignItems, Direction, DisplayMode, FlexWrap, JustifyContent, Overflow, PositionType, TextWrap,
};

/// 维度值：绝对值或百分比。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Dimension {
    /// 绝对值。
    Absolute(f64),
    /// 百分比（0-100）。
    Percent(f64),
    /// 自动。
    #[default]
    Auto,
}

/// 边距值。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EdgeValues {
    pub top: Option<f64>,
    pub right: Option<f64>,
    pub bottom: Option<f64>,
    pub left: Option<f64>,
}

impl EdgeValues {
    pub fn zero() -> Self {
        Self::default()
    }

    pub fn all(value: f64) -> Self {
        Self {
            top: Some(value),
            right: Some(value),
            bottom: Some(value),
            left: Some(value),
        }
    }

    pub fn horizontal(value: f64) -> Self {
        Self {
            left: Some(value),
            right: Some(value),
            ..Self::default()
        }
    }

    pub fn vertical(value: f64) -> Self {
        Self {
            top: Some(value),
            bottom: Some(value),
            ..Self::default()
        }
    }

    pub fn top_or(&self, default: f64) -> f64 {
        self.top.unwrap_or(default)
    }

    pub fn right_or(&self, default: f64) -> f64 {
        self.right.unwrap_or(default)
    }

    pub fn bottom_or(&self, default: f64) -> f64 {
        self.bottom.unwrap_or(default)
    }

    pub fn left_or(&self, default: f64) -> f64 {
        self.left.unwrap_or(default)
    }
}

/// 间隙值。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GapValues {
    pub row: Option<f64>,
    pub column: Option<f64>,
}

impl GapValues {
    pub fn row_or(&self, default: f64) -> f64 {
        self.row.unwrap_or(default)
    }

    pub fn column_or(&self, default: f64) -> f64 {
        self.column.unwrap_or(default)
    }
}

/// 布局样式。
///
/// 对齐 Ink `Styles` 类型的完整布局属性集。
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutStyle {
    // ── Display ──
    pub display: DisplayMode,

    // ── Position ──
    pub position_type: PositionType,
    pub position_top: Dimension,
    pub position_right: Dimension,
    pub position_bottom: Dimension,
    pub position_left: Dimension,

    // ── Dimensions ──
    pub width: Dimension,
    pub height: Dimension,
    pub min_width: Dimension,
    pub min_height: Dimension,
    pub max_width: Dimension,
    pub max_height: Dimension,

    // ── Flex ──
    pub flex_direction: Direction,
    pub flex_grow: f64,
    pub flex_shrink: f64,
    pub flex_basis: Dimension,
    pub flex_wrap: FlexWrap,

    // ── Alignment ──
    pub align_items: AlignItems,
    pub align_self: AlignItems,
    pub justify_content: JustifyContent,

    // ── Spacing ──
    pub margin: EdgeValues,
    pub padding: EdgeValues,
    pub border: EdgeValues,
    pub gap: GapValues,

    // ── Overflow ──
    pub overflow: Overflow,

    // ── Text ──
    pub text_wrap: TextWrap,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            display: DisplayMode::Flex,
            position_type: PositionType::Relative,
            position_top: Dimension::default(),
            position_right: Dimension::default(),
            position_bottom: Dimension::default(),
            position_left: Dimension::default(),
            width: Dimension::default(),
            height: Dimension::default(),
            min_width: Dimension::default(),
            min_height: Dimension::default(),
            max_width: Dimension::default(),
            max_height: Dimension::default(),
            flex_direction: Direction::Column,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dimension::default(),
            flex_wrap: FlexWrap::NoWrap,
            align_items: AlignItems::Stretch,
            align_self: AlignItems::Auto,
            justify_content: JustifyContent::FlexStart,
            margin: EdgeValues::zero(),
            padding: EdgeValues::zero(),
            border: EdgeValues::zero(),
            gap: GapValues::default(),
            overflow: Overflow::Visible,
            text_wrap: TextWrap::Wrap,
        }
    }
}
