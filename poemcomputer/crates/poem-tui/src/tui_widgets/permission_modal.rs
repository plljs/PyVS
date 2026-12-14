//! 权限弹窗组件。
//!
//! 渲染权限请求对话框，支持允许、拒绝和始终允许操作。

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};

use crate::state::PermissionRequest;
use crate::theme::Theme;

/// 权限弹窗组件。
///
/// 纯渲染组件，不持有状态。
pub struct PermissionModal;

impl PermissionModal {
    /// 渲染权限弹窗。
    ///
    /// `area` 是渲染区域；`request` 是权限请求；`theme` 是主题；
    /// `selected_option` 是当前选中的选项索引（0=允许, 1=拒绝, 2=始终允许）。
    pub fn render(
        area: Rect,
        buf: &mut Buffer,
        request: &PermissionRequest,
        theme: &Theme,
        selected_option: usize,
    ) {
        // 计算弹窗区域（居中）
        let modal = Self::centered_rect(50, 40, area);

        // 清除背景
        Clear.render(modal, buf);

        // 渲染完整弹窗背景和边框。仅清除区域会留下底层内容可见；使用主题的
        // selection 样式填充整个矩形，并将其背景合并到所有内容样式中，避免
        // 文本绘制时把内部单元格恢复为透明。
        let modal_style = theme.selection;
        let modal_background = modal_style.bg.expect("selection has a background");
        buf.set_style(modal, modal_style);
        let block = theme.block_active("权限请求").style(modal_style);
        let inner = block.inner(modal);
        Widget::render(block, modal, buf);

        // Block 的边框绘制会重置边框单元格背景；恢复背景以保持矩形完整。
        for x in modal.x..modal.right() {
            buf[(x, modal.y)].set_bg(modal_background);
            if modal.height > 1 {
                buf[(x, modal.bottom() - 1)].set_bg(modal_background);
            }
        }
        for y in modal.y..modal.bottom() {
            buf[(modal.x, y)].set_bg(modal_background);
            if modal.width > 1 {
                buf[(modal.right() - 1, y)].set_bg(modal_background);
            }
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // 工具名称和描述
                Constraint::Length(2), // 参数
                Constraint::Min(1),    // 操作按钮
            ])
            .split(inner);

        // 工具名称和描述
        let tool_line = Line::from(vec![
            Span::styled("工具: ", theme.dim),
            Span::styled(&request.tool_name, theme.title),
        ]);
        buf.set_line(chunks[0].x, chunks[0].y, &tool_line, chunks[0].width);

        let desc_line = Line::from(vec![
            Span::styled("操作: ", theme.dim),
            Span::styled(
                &request.description,
                ratatui::style::Style::default().fg(theme.foreground),
            ),
        ]);
        buf.set_line(chunks[1].x, chunks[1].y + 1, &desc_line, chunks[1].width);

        // 操作按钮
        let options = [
            poem_i18n::t("tui.label.0174e5b7d105"),
            poem_i18n::t("tui.label.3fb3a7d3d9a3"),
            poem_i18n::t("tui.label.4bf5e457c1fe"),
        ];
        let button_line = Line::from(
            options
                .iter()
                .enumerate()
                .map(|(i, opt)| {
                    let style = if i == selected_option {
                        theme.selection
                    } else {
                        theme.dim
                    };
                    Span::styled(format!("  {opt}  "), style)
                })
                .collect::<Vec<_>>(),
        );
        buf.set_line(chunks[2].x, chunks[2].y, &button_line, chunks[2].width);

        // 内容样式可能覆盖 Block 的背景；恢复所有透明单元格。
        for y in modal.y..modal.bottom() {
            for x in modal.x..modal.right() {
                if buf[(x, y)].bg == ratatui::style::Color::Reset {
                    buf[(x, y)].set_bg(modal_background);
                }
            }
        }
    }

    /// 计算居中矩形。
    ///
    /// `percent_x` 和 `percent_y` 是宽高百分比；`r` 是父区域。
    fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
        let popup_layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage((100 - percent_y) / 2),
                Constraint::Percentage(percent_y),
                Constraint::Percentage((100 - percent_y) / 2),
            ])
            .split(r);

        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage((100 - percent_x) / 2),
                Constraint::Percentage(percent_x),
                Constraint::Percentage((100 - percent_x) / 2),
            ])
            .split(popup_layout[1])[1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> PermissionRequest {
        PermissionRequest {
            id: "req-1".to_string(),
            description: "读取文件 /path/to/file".to_string(),
            tool_name: "read_file".to_string(),
            parameters: "/path/to/file".to_string(),
        }
    }

    /// 校验权限弹窗渲染不崩溃。
    #[test]
    fn permission_modal_renders() {
        let request = sample_request();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        PermissionModal::render(area, &mut buf, &request, &theme, 0);
    }

    /// 校验权限弹窗渲染不崩溃（不同选项）。
    #[test]
    fn permission_modal_renders_different_option() {
        let request = sample_request();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        PermissionModal::render(area, &mut buf, &request, &theme, 1);
    }

    /// 校验权限弹窗覆盖整个矩形，而不是只给文字单元格着色。
    #[test]
    fn permission_modal_fills_complete_background() {
        let request = sample_request();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        PermissionModal::render(area, &mut buf, &request, &theme, 0);

        let modal = PermissionModal::centered_rect(50, 40, area);
        let expected_background = theme.selection.bg.expect("selection has a background");
        for y in modal.y..modal.bottom() {
            for x in modal.x..modal.right() {
                assert_eq!(
                    buf[(x, y)].bg,
                    expected_background,
                    "modal cell ({x}, {y}) must have the modal background"
                );
            }
        }
    }

    /// 校验弹窗仍绘制边框，而背景填充不会遮住边框。
    #[test]
    fn permission_modal_keeps_complete_border() {
        let request = sample_request();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        PermissionModal::render(area, &mut buf, &request, &theme, 0);

        let modal = PermissionModal::centered_rect(50, 40, area);
        assert_eq!(buf[(modal.x, modal.y)].symbol(), "╭");
        assert_eq!(buf[(modal.right() - 1, modal.y)].symbol(), "╮");
        assert_eq!(buf[(modal.x, modal.bottom() - 1)].symbol(), "╰");
        assert_eq!(buf[(modal.right() - 1, modal.bottom() - 1)].symbol(), "╯");
    }

    /// 校验居中矩形计算。
    #[test]
    fn centered_rect_calculation() {
        let area = Rect::new(0, 0, 100, 50);
        let centered = PermissionModal::centered_rect(50, 40, area);
        assert!(centered.width <= 50);
        assert!(centered.height <= 20);
    }

    /// 校验居中矩形计算（小区域）。
    #[test]
    fn centered_rect_small_area() {
        let area = Rect::new(0, 0, 40, 10);
        let centered = PermissionModal::centered_rect(80, 80, area);
        assert!(centered.width > 0);
        assert!(centered.height > 0);
    }
}
