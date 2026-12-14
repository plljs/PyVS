//! ratatui scrollback 终端后端。
//!
//! 与 `ratatui_backend` 的 alternate screen 模式不同，此模块在终端主缓冲区渲染：
//! - 消息内容永久写入终端 scrollback（用户可用终端滚动回看）
//! - live frame（输入框 + 状态栏）使用 cursor-up + overwrite 就地重绘
//! - 不进入 alternate screen，退出时终端保留对话历史
//!
//! 设计原则：
//! - Fail-closed：终端初始化失败时返回错误而非假成功
//! - 与现有 ratatui widget 完全兼容（实现 `Backend` trait）
//! - 渲染流程与生产 `tui_app.rs` 的 scrollback 模式对齐

use std::io::{self, Write};
use std::panic;

use crossterm::{event, terminal};
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::{Color, Modifier, Style};

/// 将消息渲染到终端 scrollback 的后端。
///
/// 与标准 `CrosstermBackend` 使用 alternate screen + 双缓冲不同，此后端：
/// - 将新消息写入终端主 scrollback 缓冲区
/// - 维护 "live frame" 区域（输入框 + 状态栏），就地重绘
/// - 跟踪已 "committed" 到 scrollback 的消息数量
pub struct ScrollbackBackend {
    /// 终端输出（stdout）。
    writer: io::Stdout,
    /// live frame 缓冲区（输入框 + 状态栏）。
    live_buffer: Buffer,
    /// live frame 高度（行数）。
    live_frame_height: u16,
    /// 终端宽度。
    width: u16,
    /// 终端高度。
    height: u16,
    /// 已写入终端 scrollback 的行数。
    scrollback_lines: usize,
    /// 前一帧的 live frame 行数（用于 cursor-up 计算）。
    previous_live_lines: usize,
    /// 光标是否可见。
    cursor_visible: bool,
    /// 光标位置。
    cursor_position: Position,
}

impl ScrollbackBackend {
    /// 创建新的 scrollback 后端。
    ///
    /// `width` 和 `height` 是终端尺寸（列 x 行）。
    /// `live_frame_height` 是 live frame 区域的固定高度（默认 4：3 行输入 + 1 行状态栏）。
    pub fn new(width: u16, height: u16, live_frame_height: u16) -> Self {
        let live_frame_height = if live_frame_height == 0 {
            4
        } else {
            live_frame_height
        };
        Self {
            writer: io::stdout(),
            live_buffer: Buffer::empty(Rect::new(0, 0, width, live_frame_height)),
            live_frame_height,
            width,
            height,
            scrollback_lines: 0,
            previous_live_lines: 0,
            cursor_visible: true,
            cursor_position: Position::default(),
        }
    }

    /// 使用当前终端尺寸创建后端。
    pub fn from_terminal_size() -> io::Result<Self> {
        let (width, height) = terminal::size()?;
        Ok(Self::new(width, height, 4))
    }

    /// 将内容刷新到终端 scrollback 缓冲区。
    ///
    /// 写入的内容成为终端历史的一部分，用户可滚动回看。
    /// `content` 应该已经包含 ANSI 样式序列。
    pub fn flush_to_scrollback(&mut self, content: &str) -> io::Result<()> {
        if content.is_empty() {
            return Ok(());
        }
        let lines = content.lines().count().max(1);

        // 如果有前一帧的 live frame，先清除它
        if self.previous_live_lines > 0 {
            self.write_str(&format!(
                "\x1b[{}F",
                self.previous_live_lines.saturating_sub(1)
            ))?;
            for line in 0..self.previous_live_lines {
                if line > 0 {
                    self.write_str("\r\n")?;
                }
                self.write_str("\x1b[K")?; // 清除行
            }
            self.write_str(&format!(
                "\x1b[{}F",
                self.previous_live_lines.saturating_sub(1)
            ))?;
        }

        // 写入内容到 scrollback
        for (index, line) in content.lines().enumerate() {
            if index > 0 {
                self.write_str("\r\n")?;
            }
            self.write_str("\r")?;
            self.write_str(line)?;
            self.write_str("\x1b[K")?; // 清除行尾
        }
        self.write_str("\r\n")?;

        self.writer.flush()?;
        self.scrollback_lines += lines;
        self.previous_live_lines = 0;
        Ok(())
    }

    /// 将块内容（无 live frame 覆盖）写入 scrollback。
    ///
    /// 用于品牌横幅等一次性输出，不需要清除前一帧。
    pub fn flush_block_to_scrollback(&mut self, content: &str) -> io::Result<()> {
        if content.is_empty() {
            return Ok(());
        }

        for (index, line) in content.lines().enumerate() {
            if index > 0 {
                self.write_str("\r\n")?;
            }
            self.write_str("\r")?;
            self.write_str(line)?;
            self.write_str("\x1b[K")?;
        }
        self.write_str("\r\n")?;

        self.writer.flush()?;
        self.scrollback_lines += content.lines().count().max(1);
        Ok(())
    }

    /// 渲染 live frame（就地重绘输入框 + 状态栏）。
    ///
    /// 使用 cursor-up + overwrite 模式，不触达 scrollback。
    pub fn render_live_frame(&mut self, buffer: &Buffer) -> io::Result<()> {
        let new_lines = buffer.area.height as usize;

        // 移动光标到 live frame 顶部
        if self.previous_live_lines > 0 {
            self.write_str(&format!(
                "\x1b[{}F",
                self.previous_live_lines.saturating_sub(1)
            ))?;
        }

        // 逐行渲染
        for y in 0..buffer.area.height {
            if y > 0 {
                self.write_str("\r\n")?;
            }
            self.write_str("\r")?;

            // 渲染一行
            let mut last_style = Style::default();
            self.write_str(&style_to_ansi(Style::default()))?;

            for x in 0..buffer.area.width {
                if let Some(cell) = buffer.cell(Position::new(x, y)) {
                    let cell_style = cell.style();
                    if cell_style != last_style {
                        self.write_str(&style_to_ansi(cell_style))?;
                        last_style = cell_style;
                    }
                    self.write_str(cell.symbol())?;
                }
            }

            // 重置样式 + 清除行尾
            self.write_str(&style_to_ansi(Style::default()))?;
            self.write_str("\x1b[K")?;
        }

        // 如果新帧比旧帧短，清除多余行
        if new_lines < self.previous_live_lines {
            for _ in 0..(self.previous_live_lines - new_lines) {
                self.write_str("\r\n\x1b[K")?;
            }
            self.write_str(&format!("\x1b[{}F", self.previous_live_lines - new_lines))?;
        }

        self.writer.flush()?;
        self.previous_live_lines = new_lines.max(1);
        Ok(())
    }

    /// 处理终端尺寸变化。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.live_buffer = Buffer::empty(Rect::new(0, 0, width, self.live_frame_height));
    }

    /// 获取已提交到 scrollback 的行数。
    pub fn scrollback_lines(&self) -> usize {
        self.scrollback_lines
    }

    /// 获取前一帧的 live frame 行数。
    pub fn previous_live_lines(&self) -> usize {
        self.previous_live_lines
    }

    fn write_str(&mut self, s: &str) -> io::Result<()> {
        self.writer.write_all(s.as_bytes())?;
        Ok(())
    }
}

/// 将 ratatui `Style` 转换为 ANSI 转义序列。
fn style_to_ansi(style: Style) -> String {
    let mut seq = String::with_capacity(32);
    seq.push_str("\x1b[0"); // 重置

    if style.fg != Some(Color::Reset) {
        if let Some(fg) = style.fg {
            seq.push_str(&format!(";{}", color_to_ansi_index(fg)));
        }
    }

    if style.bg != Some(Color::Reset) {
        if let Some(bg) = style.bg {
            seq.push_str(&format!(";{}", color_to_ansi_index(bg) + 10));
        }
    }

    let modifiers = style.add_modifier;
    if modifiers.intersects(Modifier::BOLD) {
        seq.push_str(";1");
    }
    if modifiers.intersects(Modifier::DIM) {
        seq.push_str(";2");
    }
    if modifiers.intersects(Modifier::ITALIC) {
        seq.push_str(";3");
    }
    if modifiers.intersects(Modifier::UNDERLINED) {
        seq.push_str(";4");
    }
    if modifiers.intersects(Modifier::SLOW_BLINK) || modifiers.intersects(Modifier::RAPID_BLINK) {
        seq.push_str(";5");
    }
    if modifiers.intersects(Modifier::REVERSED) {
        seq.push_str(";7");
    }
    if modifiers.intersects(Modifier::CROSSED_OUT) {
        seq.push_str(";9");
    }

    seq.push('m');
    seq
}

/// 将 ratatui `Color` 转换为 ANSI 256 色索引。
fn color_to_ansi_index(color: Color) -> u8 {
    match color {
        Color::Reset => 0,
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::White => 7,
        Color::Gray => 8,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::Indexed(n) => n,
        // 16M color 降级到近似 256 色
        Color::Rgb(r, g, b) => rgb_to_ansi256(r, g, b),
    }
}

/// 将 RGB 颜色近似到 ANSI 256 色索引。
fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    // 16 色近似
    let r_idx = if r > 127 { 1 } else { 0 };
    let g_idx = if g > 127 { 1 } else { 0 };
    let b_idx = if b > 127 { 1 } else { 0 };
    let idx16 = r_idx * 1 + g_idx * 2 + b_idx * 4 + 8;

    // 如果是纯灰度，使用 232-255 范围
    let is_gray = r == g && g == b;
    if is_gray {
        if r < 8 {
            return 16; // 近似黑
        }
        if r > 248 {
            return 231; // 近似白
        }
        return ((r as u16 - 8) / 10 + 232) as u8;
    }

    // 使用 6x6x6 色立方体（16-231）
    let r_cube = (r as u16 * 5 / 255) as u8;
    let g_cube = (g as u16 * 5 / 255) as u8;
    let b_cube = (b as u16 * 5 / 255) as u8;
    let idx216 = 16 + 36 * r_cube + 6 * g_cube + b_cube;

    // 选择更近的匹配
    let dist16 = color_dist_16(r, g, b, idx16);
    let dist216 = color_dist_216(r, g, b, idx216);

    if dist16 <= dist216 { idx16 } else { idx216 }
}

fn color_dist_16(r: u8, g: u8, b: u8, idx: u8) -> u32 {
    let (cr, cg, cb) = ansi16_rgb(idx);
    let dr = (r as i32 - cr as i32).abs() as u32;
    let dg = (g as i32 - cg as i32).abs() as u32;
    let db = (b as i32 - cb as i32).abs() as u32;
    dr * dr + dg * dg + db * db
}

fn color_dist_216(r: u8, g: u8, b: u8, idx: u8) -> u32 {
    let (cr, cg, cb) = ansi216_rgb(idx);
    let dr = (r as i32 - cr as i32).abs() as u32;
    let dg = (g as i32 - cg as i32).abs() as u32;
    let db = (b as i32 - cb as i32).abs() as u32;
    dr * dr + dg * dg + db * db
}

fn ansi16_rgb(idx: u8) -> (u8, u8, u8) {
    match idx {
        0 => (0, 0, 0),
        1 => (128, 0, 0),
        2 => (0, 128, 0),
        3 => (128, 128, 0),
        4 => (0, 0, 128),
        5 => (128, 0, 128),
        6 => (0, 128, 128),
        7 => (192, 192, 192),
        8 => (128, 128, 128),
        9 => (255, 0, 0),
        10 => (0, 255, 0),
        11 => (255, 255, 0),
        12 => (0, 0, 255),
        13 => (255, 0, 255),
        14 => (0, 255, 255),
        15 => (255, 255, 255),
        _ => (0, 0, 0),
    }
}

fn ansi216_rgb(idx: u8) -> (u8, u8, u8) {
    if idx < 16 || idx > 231 {
        return (0, 0, 0);
    }
    let v = idx - 16;
    let r = (v / 36) * 51;
    let g = ((v % 36) / 6) * 51;
    let b = (v % 6) * 51;
    (r, g, b)
}

impl Backend for ScrollbackBackend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if y < self.live_frame_height && x < self.width {
                if let Some(buffer_cell) = self.live_buffer.cell_mut(Position::new(x, y)) {
                    *buffer_cell = cell.clone();
                }
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = false;
        self.write_str("\x1b[?25l")
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = true;
        self.write_str("\x1b[?25h")
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor_position)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let pos = position.into();
        self.cursor_position = pos;
        // 光标位置相对于 live frame 底部
        let term_y = self.height.saturating_sub(self.live_frame_height) + pos.y;
        self.write_str(&format!("\x1b[{};{}H", term_y + 1, pos.x + 1))
    }

    fn clear(&mut self) -> io::Result<()> {
        // 只清除 live frame，不触达 scrollback
        self.write_str("\x1b[J")
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        match clear_type {
            ClearType::All => self.clear(),
            ClearType::AfterCursor => self.write_str("\x1b[J"),
            ClearType::BeforeCursor => self.write_str("\x1b[1J"),
            ClearType::CurrentLine => self.write_str("\x1b[2K"),
            ClearType::UntilNewLine => self.write_str("\x1b[K"),
        }
    }

    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(self.width, self.height))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.width, self.height),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        // 当内容从顶部滚出时，将其推入 scrollback
        self.scrollback_lines += n as usize;
        for _ in 0..n {
            self.write_str("\r\n")?;
        }
        Ok(())
    }
}

// ── Scrollback Terminal 包装器 ──

/// Scrollback 模式的终端包装器。
///
/// 管理 scrollback 模式渲染的完整生命周期：
/// - 初始化/恢复终端
/// - 消息 scrollback 追踪
/// - live frame 渲染
pub struct ScrollbackTerminal {
    /// ratatui Terminal 实例。
    terminal: Terminal<ScrollbackBackend>,
    /// 已提交到 scrollback 的消息数量。
    committed_message_count: usize,
    /// 是否处于 raw mode。
    raw_mode: bool,
    /// 是否启用了 bracketed paste。
    bracketed_paste: bool,
}

impl ScrollbackTerminal {
    /// 初始化 scrollback 终端模式。
    ///
    /// 进入 raw mode 但不进入 alternate screen。
    /// 设置 panic hook 确保异常时恢复终端。
    pub fn setup() -> io::Result<Self> {
        // 设置 panic hook
        let original_hook = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore_scrollback_terminal_internal();
            original_hook(info);
        }));

        // 进入 raw mode
        terminal::enable_raw_mode()?;

        // 启用 bracketed paste
        let mut stdout = io::stdout();
        crossterm::execute!(stdout, event::EnableBracketedPaste)?;

        // 创建后端和终端
        let backend = ScrollbackBackend::from_terminal_size()?;
        let terminal = Terminal::new(backend)?;

        Ok(Self {
            terminal,
            committed_message_count: 0,
            raw_mode: true,
            bracketed_paste: true,
        })
    }

    /// 恢复终端到正常模式。
    pub fn restore(&mut self) -> io::Result<()> {
        if self.bracketed_paste {
            crossterm::execute!(io::stdout(), event::DisableBracketedPaste)?;
            self.bracketed_paste = false;
        }
        if self.raw_mode {
            terminal::disable_raw_mode()?;
            self.raw_mode = false;
        }
        self.terminal.backend_mut().show_cursor()?;
        Ok(())
    }

    /// 获取终端的可变引用。
    pub fn terminal_mut(&mut self) -> &mut Terminal<ScrollbackBackend> {
        &mut self.terminal
    }

    /// 获取后端的可变引用。
    pub fn backend_mut(&mut self) -> &mut ScrollbackBackend {
        self.terminal.backend_mut()
    }

    /// 获取已提交消息数。
    pub fn committed_message_count(&self) -> usize {
        self.committed_message_count
    }

    /// 设置已提交消息数。
    pub fn set_committed_message_count(&mut self, count: usize) {
        self.committed_message_count = count;
    }

    /// 将内容刷新到 scrollback。
    pub fn flush_to_scrollback(&mut self, content: &str) -> io::Result<()> {
        self.terminal.backend_mut().flush_to_scrollback(content)
    }

    /// 将块内容写入 scrollback。
    pub fn flush_block_to_scrollback(&mut self, content: &str) -> io::Result<()> {
        self.terminal
            .backend_mut()
            .flush_block_to_scrollback(content)
    }

    /// 渲染 live frame。
    pub fn render_live_frame(&mut self, buffer: &Buffer) -> io::Result<()> {
        self.terminal.backend_mut().render_live_frame(buffer)
    }

    /// 使用 ratatui 的 Terminal::draw 渲染 live frame。
    ///
    /// 此方法渲染到 off-screen buffer，然后调用 `render_live_frame` 输出到终端。
    pub fn draw_live_frame<F>(&mut self, f: F) -> io::Result<()>
    where
        F: FnOnce(&mut ratatui::Frame),
    {
        // 获取 live frame 区域
        let _live_height = self.terminal.backend().live_frame_height;
        let _width = self.terminal.backend().width;

        // 使用 terminal.draw 渲染
        self.terminal.draw(|frame| {
            f(frame);
        })?;

        // terminal.draw 之后，手工创建一个 buffer 用于 render_live_frame
        // 先在可变借用之前克隆 buffer
        let live_buffer = self.terminal.backend().live_buffer.clone();
        self.terminal
            .backend_mut()
            .render_live_frame(&live_buffer)?;

        Ok(())
    }

    /// 处理终端尺寸变化。
    pub fn resize(&mut self, width: u16, height: u16) -> io::Result<()> {
        self.terminal.backend_mut().resize(width, height);
        self.terminal.resize(Rect::new(0, 0, width, height))?;
        Ok(())
    }
}

/// 安全地取 live_frame_height 和 buffer_height 的最小值。
#[allow(dead_code)]
fn live_frame_height_min(a: u16, b: u16) -> u16 {
    a.min(b)
}

impl Drop for ScrollbackTerminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// 内部恢复函数（不依赖 Terminal 实例）。
///
/// 用于 panic hook 中恢复终端状态。
fn restore_scrollback_terminal_internal() {
    let _ = terminal::disable_raw_mode();
    let _ = crossterm::execute!(io::stdout(), event::DisableBracketedPaste);
}

// ── 公共便捷函数 ──

/// 初始化 scrollback 终端。
///
/// 进入 raw mode 但不进入 alternate screen。
/// 内容写入终端主 scrollback 缓冲区。
pub fn setup_scrollback_terminal() -> io::Result<ScrollbackTerminal> {
    ScrollbackTerminal::setup()
}

/// 恢复 scrollback 终端到正常模式。
pub fn restore_scrollback_terminal(terminal: &mut ScrollbackTerminal) -> io::Result<()> {
    terminal.restore()
}

// ── 测试 ──

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollback_backend_new_creates_correct_buffers() {
        let backend = ScrollbackBackend::new(80, 24, 4);
        assert_eq!(backend.width, 80);
        assert_eq!(backend.height, 24);
        assert_eq!(backend.live_frame_height, 4);
        assert_eq!(backend.scrollback_lines, 0);
        assert_eq!(backend.previous_live_lines, 0);
    }

    #[test]
    fn scrollback_backend_default_live_frame_height() {
        let backend = ScrollbackBackend::new(80, 24, 0);
        assert_eq!(backend.live_frame_height, 4); // 默认值
    }

    #[test]
    fn style_to_ansi_default_is_reset() {
        let style = Style::default();
        let ansi = style_to_ansi(style);
        assert!(ansi.starts_with("\x1b[0"));
        assert!(ansi.ends_with('m'));
    }

    #[test]
    fn style_to_ansi_bold() {
        let style = Style::default().add_modifier(Modifier::BOLD);
        let ansi = style_to_ansi(style);
        assert!(ansi.contains(";1"));
    }

    #[test]
    fn style_to_ansi_fg_color() {
        let style = Style::default().fg(Color::Red);
        let ansi = style_to_ansi(style);
        assert!(ansi.contains(";1")); // ANSI 红 = 1
    }

    #[test]
    fn style_to_ansi_bg_color() {
        let style = Style::default().bg(Color::Blue);
        let ansi = style_to_ansi(style);
        assert!(ansi.contains(";14")); // ANSI 蓝 bg = 4 + 10 = 14
    }

    #[test]
    fn color_to_ansi_index_named_colors() {
        assert_eq!(color_to_ansi_index(Color::Black), 0);
        assert_eq!(color_to_ansi_index(Color::Red), 1);
        assert_eq!(color_to_ansi_index(Color::Green), 2);
        assert_eq!(color_to_ansi_index(Color::Yellow), 3);
        assert_eq!(color_to_ansi_index(Color::Blue), 4);
        assert_eq!(color_to_ansi_index(Color::Magenta), 5);
        assert_eq!(color_to_ansi_index(Color::Cyan), 6);
        assert_eq!(color_to_ansi_index(Color::White), 7);
    }

    #[test]
    fn color_to_ansi_index_indexed() {
        assert_eq!(color_to_ansi_index(Color::Indexed(42)), 42);
    }

    #[test]
    fn rgb_to_ansi256_gray() {
        // 纯灰度使用 232-255 范围
        let gray = rgb_to_ansi256(128, 128, 128);
        assert!((232..=255).contains(&gray));
    }

    #[test]
    fn rgb_to_ansi256_black() {
        assert_eq!(rgb_to_ansi256(0, 0, 0), 16);
    }

    #[test]
    fn rgb_to_ansi256_white() {
        assert_eq!(rgb_to_ansi256(255, 255, 255), 231);
    }

    #[test]
    fn scrollback_backend_resize() {
        let mut backend = ScrollbackBackend::new(80, 24, 4);
        backend.resize(120, 40);
        assert_eq!(backend.width, 120);
        assert_eq!(backend.height, 40);
        // live_frame_height 保持不变
        assert_eq!(backend.live_frame_height, 4);
    }

    #[test]
    fn restore_scrollback_terminal_internal_no_panic() {
        // 在测试环境中，终端可能未初始化，但不应 panic
        restore_scrollback_terminal_internal();
    }

    #[test]
    fn live_frame_height_min_works() {
        assert_eq!(live_frame_height_min(4, 4), 4);
        assert_eq!(live_frame_height_min(4, 2), 2);
        assert_eq!(live_frame_height_min(0, 4), 0);
    }

    #[test]
    fn backend_size_matches_dimensions() {
        let backend = ScrollbackBackend::new(80, 24, 4);
        let size = backend.size().unwrap();
        assert_eq!(size.width, 80);
        assert_eq!(size.height, 24);
    }
}
