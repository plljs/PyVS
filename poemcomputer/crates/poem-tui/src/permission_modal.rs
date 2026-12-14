//! 权限弹窗 widget。
//!
//! 使用 ratatui 渲染居中 Modal 弹窗，支持键盘导航选择允许/拒绝/始终允许。

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};

use poem_i18n::t;

use crate::views::theme::Theme;

/// 权限弹窗选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOption {
    /// 选项标签。
    pub label: String,
    /// 选项说明。
    pub description: String,
    /// 是否为推荐选项。
    pub recommended: bool,
}

impl PermissionOption {
    /// 创建权限选项。
    pub fn new(
        label: impl Into<String>,
        description: impl Into<String>,
        recommended: bool,
    ) -> Self {
        Self {
            label: label.into(),
            description: description.into(),
            recommended,
        }
    }
}

/// 权限弹窗决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 允许本次。
    Allow,
    /// 拒绝。
    Deny,
    /// 始终允许。
    AlwaysAllow,
}

/// 权限弹窗状态。
#[derive(Debug, Clone)]
pub struct PermissionModalState {
    /// 工具名称。
    pub tool_name: String,
    /// 权限描述。
    pub description: String,
    /// 选项列表。
    pub options: Vec<PermissionOption>,
    /// 当前选中索引。
    pub selected_index: usize,
    /// 是否可见。
    pub visible: bool,
    /// 最终决策（确认后设置）。
    pub decision: Option<PermissionDecision>,
}

impl PermissionModalState {
    /// 创建权限弹窗状态。
    pub fn new(
        tool_name: impl Into<String>,
        description: impl Into<String>,
        options: Vec<PermissionOption>,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            description: description.into(),
            options,
            selected_index: 0,
            visible: true,
            decision: None,
        }
    }

    /// 创建默认权限弹窗（允许/拒绝/始终允许）。
    pub fn default_for_tool(tool_name: impl Into<String>, description: impl Into<String>) -> Self {
        let options = vec![
            PermissionOption::new(
                t("permission.allow"),
                t("permission.allowDescription"),
                true,
            ),
            PermissionOption::new(t("permission.deny"), t("permission.denyDescription"), false),
            PermissionOption::new(
                t("permission.alwaysAllow"),
                t("permission.alwaysAllowDescription"),
                false,
            ),
        ];
        Self::new(tool_name, description, options)
    }

    /// 选择上一个选项。
    pub fn select_prev(&mut self) {
        self.selected_index = self.selected_index.saturating_sub(1);
    }

    /// 选择下一个选项。
    pub fn select_next(&mut self) {
        if !self.options.is_empty() {
            self.selected_index = (self.selected_index + 1).min(self.options.len() - 1);
        }
    }

    /// 确认当前选择。
    pub fn confirm(&mut self) {
        self.decision = Some(match self.selected_index {
            0 => PermissionDecision::Allow,
            1 => PermissionDecision::Deny,
            2 => PermissionDecision::AlwaysAllow,
            _ => PermissionDecision::Deny,
        });
        self.visible = false;
    }

    /// 取消弹窗（等同拒绝）。
    pub fn cancel(&mut self) {
        self.decision = Some(PermissionDecision::Deny);
        self.visible = false;
    }

    /// 判断是否已做出决策。
    pub fn is_decided(&self) -> bool {
        self.decision.is_some()
    }

    /// 渲染弹窗到 ratatui Buffer。
    pub fn render_widget(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if !self.visible {
            return;
        }

        // 计算居中区域（弹窗宽度 60，高度自适应）
        let popup_width = 60.min(area.width.saturating_sub(4));
        let popup_height = (8 + self.options.len() as u16).min(area.height.saturating_sub(4));
        let popup_area = centered_rect(popup_width, popup_height, area);

        // 清除背景
        Clear.render(popup_area, buf);

        // 弹窗边框
        let block = Block::default()
            .title(format!(
                " {} {} ",
                self.tool_name,
                t("permission.requestPermission")
            ))
            .borders(Borders::ALL)
            .border_style(theme.border_active)
            .style(Style::default().bg(Color::Rgb(30, 30, 40)));

        let inner = block.inner(popup_area);
        block.render(popup_area, buf);

        // 分割内部区域：描述 + 选项
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),                         // 描述
                Constraint::Length(self.options.len() as u16), // 选项
            ])
            .split(inner);

        // 渲染描述
        let desc_paragraph = Paragraph::new(self.description.as_str())
            .style(Style::default().fg(Color::White))
            .wrap(Wrap { trim: false });
        desc_paragraph.render(chunks[0], buf);

        // 渲染选项列表
        for (i, option) in self.options.iter().enumerate() {
            let y = chunks[1].y + i as u16;
            if y >= chunks[1].y + chunks[1].height {
                break;
            }

            let is_selected = i == self.selected_index;
            let pointer = if is_selected { "> " } else { "  " };
            let style = if is_selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };

            let suffix = if option.recommended {
                t("permission.recommended")
            } else {
                String::new()
            };

            let line = Line::from(vec![
                Span::styled(format!("{pointer}{}{suffix}", option.label), style),
                Span::styled(
                    format!("  {}", option.description),
                    Style::default().fg(Color::DarkGray),
                ),
            ]);

            buf.set_line(chunks[1].x, y, &line, chunks[1].width);
        }
    }
}

/// 计算居中矩形。
fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(height),
            Constraint::Fill(1),
        ])
        .split(area);

    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(width),
            Constraint::Fill(1),
        ])
        .split(vertical[1]);

    horizontal[1]
}

/// Widget 实现。
impl Widget for &PermissionModalState {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let theme = Theme::default();
        self.render_widget(area, buf, &theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验默认权限弹窗创建。
    #[test]
    fn permission_modal_default_creation() {
        let modal = PermissionModalState::default_for_tool("Read", "读取文件 /tmp/test.txt");
        assert!(modal.visible);
        assert_eq!(modal.options.len(), 3);
        assert_eq!(modal.selected_index, 0);
        assert!(!modal.is_decided());
    }

    /// 校验选项导航。
    #[test]
    fn permission_modal_navigation() {
        let mut modal = PermissionModalState::default_for_tool("Write", "写入文件");
        assert_eq!(modal.selected_index, 0);

        modal.select_next();
        assert_eq!(modal.selected_index, 1);

        modal.select_next();
        assert_eq!(modal.selected_index, 2);

        // 不超出范围
        modal.select_next();
        assert_eq!(modal.selected_index, 2);

        modal.select_prev();
        assert_eq!(modal.selected_index, 1);

        // 不低于 0
        modal.select_prev();
        assert_eq!(modal.selected_index, 0);
        modal.select_prev();
        assert_eq!(modal.selected_index, 0);
    }

    /// 校验确认选择（允许）。
    #[test]
    fn permission_modal_confirm_allow() {
        let mut modal = PermissionModalState::default_for_tool("Read", "读取文件");
        modal.confirm();
        assert!(modal.is_decided());
        assert_eq!(modal.decision, Some(PermissionDecision::Allow));
        assert!(!modal.visible);
    }

    /// 校验确认选择（拒绝）。
    #[test]
    fn permission_modal_confirm_deny() {
        let mut modal = PermissionModalState::default_for_tool("Read", "读取文件");
        modal.select_next();
        modal.confirm();
        assert_eq!(modal.decision, Some(PermissionDecision::Deny));
    }

    /// 校验确认选择（始终允许）。
    #[test]
    fn permission_modal_confirm_always_allow() {
        let mut modal = PermissionModalState::default_for_tool("Read", "读取文件");
        modal.select_next();
        modal.select_next();
        modal.confirm();
        assert_eq!(modal.decision, Some(PermissionDecision::AlwaysAllow));
    }

    /// 校验取消弹窗。
    #[test]
    fn permission_modal_cancel() {
        let mut modal = PermissionModalState::default_for_tool("Read", "读取文件");
        modal.cancel();
        assert!(modal.is_decided());
        assert_eq!(modal.decision, Some(PermissionDecision::Deny));
        assert!(!modal.visible);
    }

    /// 校验渲染不崩溃。
    #[test]
    fn permission_modal_render_no_panic() {
        let modal = PermissionModalState::default_for_tool("Edit", "编辑文件");
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let theme = Theme::default();
        modal.render_widget(area, &mut buf, &theme);
        // 渲染不应崩溃，且弹窗内容应出现在 buffer 中
        let content: String = buf
            .content()
            .iter()
            .map(|c| c.symbol().to_string())
            .collect();
        // 校验弹窗渲染了可见内容（选项或描述）
        assert!(content.contains("允许") || content.contains("Edit"));
    }

    /// 校验隐藏状态不渲染。
    #[test]
    fn permission_modal_hidden_no_render() {
        let mut modal = PermissionModalState::default_for_tool("Read", "读取文件");
        modal.visible = false;
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let theme = Theme::default();
        modal.render_widget(area, &mut buf, &theme);
        // 隐藏时不渲染内容
        let content: String = buf
            .content()
            .iter()
            .map(|c| c.symbol().to_string())
            .collect();
        assert!(!content.contains("请求权限"));
    }
}
