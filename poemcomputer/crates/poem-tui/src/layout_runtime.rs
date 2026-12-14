use crate::{TuiError, Viewport};
use poem_i18n::t;

/// 布局约束。
///
/// 约束用于终端运行时裁剪离屏布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutConstraint {
    /// 最小宽度。
    pub min_width: usize,
    /// 最小高度。
    pub min_height: usize,
    /// 最大宽度。
    pub max_width: usize,
    /// 最大高度。
    pub max_height: usize,
}

impl LayoutConstraint {
    /// 创建布局约束。
    ///
    /// 返回值保证最小值不大于最大值。
    pub fn new(
        min_width: usize,
        min_height: usize,
        max_width: usize,
        max_height: usize,
    ) -> Result<Self, TuiError> {
        if min_width == 0 || min_height == 0 || min_width > max_width || min_height > max_height {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.layoutConstraintInvalid"),
            });
        }
        Ok(Self {
            min_width,
            min_height,
            max_width,
            max_height,
        })
    }

    /// 将视口裁剪到约束内。
    ///
    /// `viewport` 是原始视口；返回值是裁剪视口。
    pub fn clamp(self, viewport: Viewport) -> Result<Viewport, TuiError> {
        Viewport::new(
            viewport.width.clamp(self.min_width, self.max_width),
            viewport.height.clamp(self.min_height, self.max_height),
        )
    }
}
