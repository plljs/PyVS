//! 节点到输出渲染。
//!
//! 对齐 Ink 的 `render-node-to-output.ts`，递归将布局树渲染到输出缓冲区。

use crate::core::{BorderStyle, Direction, TextStyle};
use crate::output::Output;
use crate::screen::StylePool;
pub use crate::text_width::{text_display_width, truncate_display_width};

/// 渲染选项。
#[derive(Debug, Clone)]
pub struct RenderNodeOptions {
    /// 前一帧的屏幕（用于 blit 优化）。
    pub prev_screen: Option<usize>,
    /// 是否启用 ANSI 样式。
    pub ansi: bool,
}

impl Default for RenderNodeOptions {
    fn default() -> Self {
        Self {
            prev_screen: None,
            ansi: true,
        }
    }
}

/// 渲染的文本行。
#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub text: String,
    pub style: TextStyle,
}

/// 渲染上下文。
pub struct RenderContext<'a> {
    pub output: &'a mut Output,
    pub style_pool: &'a mut StylePool,
    pub options: &'a RenderNodeOptions,
}

/// 简化的可渲染节点。
#[derive(Debug, Clone)]
pub enum RenderableNode {
    /// 文本节点。
    Text { text: String, style: TextStyle },
    /// 容器节点。
    Container {
        direction: Direction,
        padding_left: usize,
        padding_top: usize,
        padding_right: usize,
        padding_bottom: usize,
        border: Option<BorderStyle>,
        border_color: Option<TextStyle>,
        children: Vec<RenderableNode>,
        width: Option<usize>,
        height: Option<usize>,
    },
    /// 空行。
    EmptyLine,
}

impl RenderableNode {
    /// 从旧的 UiNode 创建。
    pub fn from_ui_node(node: &crate::core::UiNode) -> Self {
        match node {
            crate::core::UiNode::Text(text_node) => RenderableNode::Text {
                text: text_node.text.clone(),
                style: text_node.style.clone(),
            },
            crate::core::UiNode::Box {
                direction,
                padding_left,
                children,
            } => RenderableNode::Container {
                direction: *direction,
                padding_left: *padding_left,
                padding_top: 0,
                padding_right: 0,
                padding_bottom: 0,
                border: None,
                border_color: None,
                children: children.iter().map(RenderableNode::from_ui_node).collect(),
                width: None,
                height: None,
            },
            crate::core::UiNode::EmptyLine => RenderableNode::EmptyLine,
        }
    }

    /// 测量节点的显示尺寸（宽度, 高度）。
    pub fn measure(&self) -> (usize, usize) {
        match self {
            RenderableNode::Text { text, .. } => (text_display_width(text), 1),
            RenderableNode::EmptyLine => (0, 1),
            RenderableNode::Container {
                direction,
                padding_left,
                padding_top,
                padding_right,
                padding_bottom,
                children,
                width,
                height,
                ..
            } => {
                let pad_h = padding_left + padding_right;
                let pad_v = padding_top + padding_bottom;
                let (content_w, content_h) = match direction {
                    Direction::Column => {
                        let mut w = 0usize;
                        let mut h = 0usize;
                        for child in children {
                            let (cw, ch) = child.measure();
                            w = w.max(cw);
                            h += ch;
                        }
                        (w, h)
                    }
                    Direction::Row => {
                        let mut w = 0usize;
                        let mut h = 0usize;
                        for child in children {
                            let (cw, ch) = child.measure();
                            w += cw;
                            h = h.max(ch);
                        }
                        (w, h)
                    }
                    _ => {
                        let mut w = 0usize;
                        let mut h = 0usize;
                        for child in children {
                            let (cw, ch) = child.measure();
                            w = w.max(cw);
                            h += ch;
                        }
                        (w, h)
                    }
                };
                (
                    width.unwrap_or(content_w + pad_h),
                    height.unwrap_or(content_h + pad_v),
                )
            }
        }
    }

    /// 渲染节点到输出。
    pub fn render(&self, ctx: &mut RenderContext, offset_x: usize, offset_y: usize) {
        match self {
            RenderableNode::Text { text, style } => {
                render_text(ctx, text, style, offset_x, offset_y);
            }
            RenderableNode::EmptyLine => {
                // 空行不写任何内容
            }
            RenderableNode::Container {
                direction,
                padding_left,
                padding_top,
                padding_right: _,
                padding_bottom: _,
                border,
                border_color,
                children,
                width,
                height,
            } => {
                let inner_x = offset_x + padding_left;
                let inner_y = offset_y + padding_top;

                // 渲染边框
                if let Some(border_style) = border {
                    render_border(
                        ctx,
                        offset_x,
                        offset_y,
                        width.unwrap_or(ctx.output.width),
                        height.unwrap_or(ctx.output.height),
                        border_style,
                        border_color,
                    );
                }

                // 渲染子节点
                match direction {
                    Direction::Column => {
                        let mut y = inner_y;
                        for child in children {
                            child.render(ctx, inner_x, y);
                            let (_, ch) = child.measure();
                            y += ch.max(1);
                        }
                    }
                    Direction::Row => {
                        let mut x = inner_x;
                        for child in children {
                            child.render(ctx, x, inner_y);
                            let (cw, _) = child.measure();
                            x += cw.max(1);
                        }
                    }
                    _ => {
                        let mut y = inner_y;
                        for child in children {
                            child.render(ctx, inner_x, y);
                            let (_, ch) = child.measure();
                            y += ch.max(1);
                        }
                    }
                }
            }
        }
    }
}

fn render_text(ctx: &mut RenderContext, text: &str, style: &TextStyle, x: usize, y: usize) {
    if ctx.options.ansi && style.to_ansi().is_empty() {
        ctx.output.write(x, y, text);
    } else if ctx.options.ansi {
        let styled_text = format!("{}{}{}", style.to_ansi(), text, TextStyle::reset_ansi());
        ctx.output.write(x, y, &styled_text);
    } else {
        ctx.output.write(x, y, text);
    }
}

fn render_border(
    ctx: &mut RenderContext,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    style: &BorderStyle,
    color: &Option<TextStyle>,
) {
    let chars = match style.chars() {
        Some(c) => c,
        None => return,
    };

    let apply_style = |s: &str| -> String {
        if let Some(c) = color {
            format!("{}{}{}", c.to_ansi(), s, TextStyle::reset_ansi())
        } else {
            s.to_string()
        }
    };

    // 顶部边框
    if height > 0 {
        let top_line = format!(
            "{}{}{}",
            apply_style(chars[4]),
            apply_style(&chars[0].repeat(width.saturating_sub(2).max(0))),
            apply_style(chars[5])
        );
        ctx.output.write(x, y, &top_line);
    }

    // 中间行
    for row in 1..height.saturating_sub(1) {
        if width > 0 {
            ctx.output.write(x, y + row, &apply_style(chars[3]));
        }
        if width > 1 {
            ctx.output
                .write(x + width - 1, y + row, &apply_style(chars[1]));
        }
    }

    // 底部边框
    if height > 1 {
        let bottom_line = format!(
            "{}{}{}",
            apply_style(chars[7]),
            apply_style(&chars[2].repeat(width.saturating_sub(2).max(0))),
            apply_style(chars[6])
        );
        ctx.output.write(x, y + height - 1, &bottom_line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_display_width_ascii() {
        assert_eq!(truncate_display_width("Hello World", 5), "Hello");
    }

    #[test]
    fn text_display_width_ascii() {
        assert_eq!(text_display_width("Hello"), 5);
    }

    #[test]
    fn text_display_width_handles_terminal_sequences_and_graphemes() {
        assert_eq!(text_display_width("你好ab"), 6);
        assert_eq!(text_display_width("a\u{301}b"), 2);
        assert_eq!(text_display_width("👨‍👩‍👧‍👦x"), 3);
        assert_eq!(text_display_width("red \x1b[31mhot\x1b[0m"), 7);
    }

    #[test]
    fn truncate_display_width_handles_terminal_sequences_and_graphemes() {
        assert_eq!(truncate_display_width("你好ab", 4), "你好");
        assert_eq!(truncate_display_width("a\u{301}b", 1), "a\u{301}");
        assert_eq!(truncate_display_width("👨‍👩‍👧‍👦x", 2), "👨‍👩‍👧‍👦");
    }

    #[test]
    fn renderable_from_ui_node() {
        let ui = crate::core::UiNode::text("Hello");
        let renderable = RenderableNode::from_ui_node(&ui);
        assert!(matches!(renderable, RenderableNode::Text { .. }));
    }
}
