//! 渲染器。
//!
//! 对齐 Ink 的 `renderer.ts`，支持双缓冲和差异化渲染。

use crate::core::{Color, TextStyle, UiNode, Viewport};
use crate::screen::{Cell, CellWidth, Screen, StylePool};
use crate::text_width::{
    ansi_escape_sequence_end_at_chars, display_width_grapheme, grapheme_char_ranges,
    truncate_display_width,
};

/// 渲染选项。
///
/// 该结构控制是否输出 ANSI 样式，快照默认关闭 ANSI。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    /// 是否启用 ANSI 样式。
    pub ansi: bool,
}

impl RenderOptions {
    /// 创建快照渲染选项。
    pub fn snapshot() -> Self {
        Self { ansi: false }
    }

    /// 创建终端渲染选项。
    pub fn terminal() -> Self {
        Self { ansi: true }
    }
}

/// 终端屏幕上的半开选区。
///
/// `start` 和 `end` 使用屏幕绝对坐标；端点本身按终端鼠标选择习惯包含在选区中。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSelection {
    pub start: (usize, usize),
    pub end: (usize, usize),
}

impl ScreenSelection {
    pub fn new(anchor: (usize, usize), focus: (usize, usize)) -> Option<Self> {
        if anchor == focus {
            return None;
        }
        let (start, end) = if anchor.1 < focus.1 || (anchor.1 == focus.1 && anchor.0 <= focus.0) {
            (anchor, focus)
        } else {
            (focus, anchor)
        };
        Some(Self { start, end })
    }
}

/// 离屏渲染器。
///
/// 该结构把 UI 节点树渲染为固定宽高的文本缓冲。
/// 新版本支持 Screen 缓冲区和差异化渲染。
#[derive(Debug)]
pub struct Renderer {
    /// 视口尺寸。
    viewport: Viewport,
    /// 渲染选项。
    options: RenderOptions,
    /// 样式池。
    _style_pool: StylePool,
}

impl Renderer {
    /// 构造离屏渲染器。
    pub fn new(viewport: Viewport, options: RenderOptions) -> Self {
        Self {
            viewport,
            options,
            _style_pool: StylePool::new(),
        }
    }

    /// 渲染 UI 节点为字符串。
    pub fn render(&self, node: &UiNode) -> String {
        let mut lines = render_node(node, self.options);
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
            .into_iter()
            .take(self.viewport.height)
            .map(|line| truncate_display_width(&line, self.viewport.width))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 渲染 UI 节点到 Screen 缓冲区。
    pub fn render_to_screen(&mut self, node: &UiNode) -> Screen {
        let mut screen = Screen::new(self.viewport.width, self.viewport.height, StylePool::new());
        let lines = render_node(node, self.options);

        for (y, line) in lines.iter().enumerate() {
            if y >= self.viewport.height {
                break;
            }
            let mut x = 0;
            let mut index = 0usize;
            let line_len = line.chars().count();
            let chars: Vec<char> = line.chars().collect();
            let grapheme_ranges = grapheme_char_ranges(line);
            let mut range_index = 0usize;
            while index < line_len {
                if x >= self.viewport.width {
                    break;
                }
                if let Some(sequence_end) = ansi_escape_sequence_end_at_chars(&chars, index) {
                    index = sequence_end;
                    while range_index < grapheme_ranges.len()
                        && grapheme_ranges[range_index].0 < index
                    {
                        range_index += 1;
                    }
                    continue;
                }

                while range_index < grapheme_ranges.len() && grapheme_ranges[range_index].0 < index
                {
                    range_index += 1;
                }
                let Some((offset, grapheme)) = grapheme_ranges.get(range_index).copied() else {
                    break;
                };
                if offset != index {
                    break;
                }
                let width = display_width_grapheme(grapheme);
                let grapheme_len = grapheme.chars().count();
                if width == 0 {
                    index += grapheme_len;
                    range_index += 1;
                    continue;
                }
                if x + width > self.viewport.width {
                    break;
                }
                let cell_width = if width >= 2 {
                    CellWidth::Wide
                } else {
                    CellWidth::Narrow
                };
                let cell = Cell::new(grapheme, 0, cell_width);
                screen.set_cell_at(x, y, &cell);
                x += width;
                index += grapheme_len;
                range_index += 1;
            }
        }
        screen
    }

    /// 差异化渲染：比较两个节点树，只重绘变化的部分。
    pub fn diff_render(
        &mut self,
        prev_screen: &Screen,
        node: &UiNode,
    ) -> (Screen, Vec<(usize, usize, String)>) {
        let new_screen = self.render_to_screen(node);
        let mut changes = Vec::new();

        crate::screen::diff_each(prev_screen, &new_screen, &mut |x, y, _old, new| {
            if let Some(cell) = new {
                changes.push((x, y, cell.char.clone()));
            }
        });

        (new_screen, changes)
    }

    /// 渲染 UI 节点到 Screen 缓冲区，保留样式 ID。
    ///
    /// 与 `render_to_screen()` 不同，此方法解析渲染字符串中的 ANSI 序列，
    /// 跟踪样式状态，用 StylePool 驻留样式，使每个 Cell 都有正确的 style_id。
    /// 这是 diff 渲染能正确输出带颜色 ANSI 的前置条件。
    ///
    /// 实现策略：
    /// 1. 用 render_node() 生成行字符串（已验证布局正确）
    /// 2. 逐行解析 grapheme，跟踪 ANSI SGR 状态
    /// 3. 遇到样式变化时，用 style_pool.intern_style() 驻留并更新 style_id
    pub fn render_to_screen_styled(&mut self, node: &UiNode) -> Screen {
        let mut screen = Screen::new(self.viewport.width, self.viewport.height, StylePool::new());

        // 用 render_node 生成带内联 ANSI 的行
        let lines = render_node(node, self.options);

        for (y, line) in lines.iter().enumerate() {
            if y >= self.viewport.height {
                break;
            }

            // 解析行内的 ANSI 序列并跟踪样式状态
            let mut x = 0usize;
            let mut index = 0usize;
            let chars: Vec<char> = line.chars().collect();
            let line_len = line.chars().count();
            let grapheme_ranges = grapheme_char_ranges(line);
            let mut range_index = 0usize;

            // 当前样式状态
            let mut current_style = TextStyle::default();
            let mut current_style_id: u32 = 0;

            while index < line_len {
                if x >= self.viewport.width {
                    break;
                }

                // 检测 ANSI 序列
                if let Some(sequence_end) = ansi_escape_sequence_end_at_chars(&chars, index) {
                    // 解析 SGR 序列并更新样式状态
                    let sequence: String = chars[index..sequence_end].iter().collect();
                    if let Some(new_style) = parse_sgr_sequence(&sequence, &current_style) {
                        current_style = new_style;
                        current_style_id = screen.style_pool.intern_style(&current_style);
                    }
                    index = sequence_end;
                    // 跳过此序列对应的 grapheme range
                    while range_index < grapheme_ranges.len()
                        && grapheme_ranges[range_index].0 < index
                    {
                        range_index += 1;
                    }
                    continue;
                }

                // 获取下一个 grapheme
                while range_index < grapheme_ranges.len() && grapheme_ranges[range_index].0 < index
                {
                    range_index += 1;
                }

                let Some((offset, grapheme)) = grapheme_ranges.get(range_index).copied() else {
                    break;
                };
                if offset != index {
                    break;
                }

                let width = display_width_grapheme(grapheme);
                let grapheme_len = grapheme.chars().count();

                // 零宽字符跳过
                if width == 0 {
                    index += grapheme_len;
                    range_index += 1;
                    continue;
                }

                // 超出右边界则停止
                if x + width > self.viewport.width {
                    break;
                }

                let cell_width = if width >= 2 {
                    CellWidth::Wide
                } else {
                    CellWidth::Narrow
                };

                // 使用当前 style_id 写入 Cell
                let cell = Cell::new(grapheme, current_style_id, cell_width);
                screen.set_cell_at(x, y, &cell);

                x += width;
                index += grapheme_len;
                range_index += 1;
            }
        }

        screen
    }

    /// 将终端文本选区覆盖到已完成的 Screen 上。
    ///
    /// 选区只修改 style_id，因此不会重新计算布局，也不会破坏宽字符尾单元或超链接。
    pub fn apply_selection(
        &mut self,
        screen: &mut Screen,
        selection: ScreenSelection,
        clip: crate::screen::Rectangle,
    ) {
        let selection_style = TextStyle::color_with_background(Color::AnsiBlack, Color::AnsiWhite);
        let style_id = screen.style_pool.intern_style(&selection_style);
        let top = selection.start.1.max(clip.y);
        let bottom = selection.end.1.min(clip.bottom().saturating_sub(1));
        if top > bottom {
            return;
        }
        for y in top..=bottom {
            let left = if y == selection.start.1 {
                selection.start.0
            } else {
                clip.x
            }
            .max(clip.x);
            let right = if y == selection.end.1 {
                selection.end.0
            } else {
                clip.right().saturating_sub(1)
            }
            .min(clip.right().saturating_sub(1));
            if left > right {
                continue;
            }
            for x in left..=right {
                screen.set_cell_style_at(x, y, style_id);
            }
        }
    }
}

pub(crate) fn render_node_to_plain_text(node: &UiNode) -> String {
    match node {
        UiNode::Text(text) => text.text.clone(),
        UiNode::EmptyLine => String::new(),
        UiNode::Box {
            direction,
            children,
            ..
        } => {
            let rendered = children
                .iter()
                .map(render_node_to_plain_text)
                .collect::<Vec<_>>();
            match direction {
                crate::core::Direction::Row | crate::core::Direction::RowReverse => {
                    rendered.join("")
                }
                crate::core::Direction::Column | crate::core::Direction::ColumnReverse => {
                    rendered.join("\n")
                }
            }
        }
    }
}

///
/// 该函数遍历 `prev` 和 `next` 的差异单元格，生成高效的光标移动 + 样式过渡 + 字符写入序列。
pub fn diff_to_ansi(prev: &Screen, next: &Screen) -> String {
    let mut out = String::new();
    // 使用 next 的 style_pool 解析样式 ID
    let style_pool = &next.style_pool;
    // 当前光标位置的样式 ID（用于避免重复设置样式）
    let mut current_style_id: u32 = 0;
    // 上一次写入的位置（用于光标移动优化）
    let mut last_pos: Option<(usize, usize)> = None;

    crate::screen::diff_each(prev, next, &mut |x, y, _old_cell, new_cell| {
        // SpacerTail 是宽字符右半格的占位单元，它的字符是空串。它对应的列
        // 已经被左侧宽字符本身绘制过。绝不能在此写入或移动光标：写空串会让
        // 终端光标原地不动，但 last_pos 却 +1，导致后续所有字符左移一格、
        // 首字符被覆盖（“吞字”）、错位写入留下清不掉的残影。直接跳过即可，
        // 下一个真实单元会因 last_pos 不连续而重新绝对定位。
        if let Some(new) = new_cell {
            if new.width == CellWidth::SpacerTail {
                return;
            }
        }

        // 1. 光标移动：只在非连续位置时输出（1-based 绝对定位）
        if last_pos != Some((x, y)) {
            out.push_str(&format!("\x1b[{};{}H", y + 1, x + 1));
        }

        // 2. 解析要写入的字形与推进宽度。空字形（如内部空占位）一律补空格，
        //    确保终端真实光标推进量与 last_pos 记账严格一致。
        let (glyph, advance) = match new_cell {
            Some(new) if !new.char.is_empty() => {
                let w = if new.width == CellWidth::Wide { 2 } else { 1 };
                (new.char.as_str(), w)
            }
            // 被清除的单元或空字形：写一个空格清除旧内容，推进 1 格。
            _ => (" ", 1usize),
        };

        // 3. 样式过渡：只在样式变化时输出
        let new_style_id = new_cell.map(|c| c.style_id).unwrap_or(0);
        if new_style_id != current_style_id {
            // 先重置再设新样式，确保样式状态干净（目标无样式时只重置）
            out.push_str("\x1b[0m");
            let to_style = style_pool.get(new_style_id);
            if !to_style.is_empty() {
                out.push_str(to_style);
            }
            current_style_id = new_style_id;
        }

        // 4. 写入字形并按真实显示宽度推进光标记账
        out.push_str(glyph);
        last_pos = Some((x + advance, y));
    });

    // 收尾：重置样式（避免样式泄漏到下一帧）
    if current_style_id != 0 {
        out.push_str("\x1b[0m");
    }

    out
}

/// Repaint changed rows atomically, clearing stale terminal cells before writing.
/// Styles are compared by value because each screen owns a separate style pool.
pub fn diff_rows_to_ansi(prev: &Screen, next: &Screen) -> String {
    let mut out = String::new();
    for y in 0..next.height {
        let changed = (0..next.width).any(|x| match (prev.cell_at(x, y), next.cell_at(x, y)) {
            (Some(a), Some(b)) => {
                a.char != b.char
                    || a.width != b.width
                    || prev.style_pool.get(a.style_id) != next.style_pool.get(b.style_id)
            }
            (a, b) => a != b,
        });
        if !changed {
            continue;
        }
        out.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[2K", y + 1));
        for x in 0..next.width {
            if let Some(cell) = next.cell_at(x, y) {
                if cell.width == CellWidth::SpacerTail {
                    continue;
                }
                // Absolute positioning also tolerates terminal/font width differences.
                out.push_str(&format!("\x1b[{};{}H\x1b[0m", y + 1, x + 1));
                out.push_str(next.style_pool.get(cell.style_id));
                out.push_str(if cell.char.is_empty() {
                    " "
                } else {
                    &cell.char
                });
            }
        }
    }
    if !out.is_empty() {
        out.push_str("\x1b[0m");
    }
    out
}

/// 解析 SGR (Select Graphic Rendition) 序列并返回更新后的 TextStyle。
///
/// 支持常见的 SGR 参数：
/// - `0` = 重置所有属性
/// - `1` = 粗体
/// - `2` = 暗淡
/// - `3` = 斜体
/// - `4` = 下划线
/// - `7` = 反色
/// - `9` = 删除线
/// - `30-37` / `90-97` = ANSI 前景色
/// - `38;5;N` = 256 色前景
/// - `38;2;R;G;B` = RGB 前景色
/// - `40-47` / `100-107` = ANSI 背景色
/// - `48;5;N` / `48;2;R;G;B` = 256/RGB 背景色
fn parse_sgr_sequence(sequence: &str, current: &TextStyle) -> Option<TextStyle> {
    // 序列格式: \x1b[...m 或 \x9b...m
    let content = if sequence.starts_with("\x1b[") && sequence.ends_with('m') {
        &sequence[2..sequence.len() - 1]
    } else if sequence.starts_with('\u{9b}') && sequence.ends_with('m') {
        &sequence[1..sequence.len() - 1]
    } else {
        return None; // 不是 SGR 序列
    };

    // 空序列 = 重置
    if content.is_empty() {
        return Some(TextStyle::default());
    }

    // 解析参数
    let params: Vec<&str> = content.split(';').collect();
    let mut style = current.clone();

    let mut i = 0;
    while i < params.len() {
        let param = params[i];
        if let Ok(code) = param.parse::<u16>() {
            match code {
                0 => return Some(TextStyle::default()), // 重置
                1 => style.bold = true,
                2 => style.dim = true,
                3 => style.italic = true,
                4 => style.underline = true,
                7 => style.inverse = true,
                9 => style.strikethrough = true,
                // ANSI 前景色 (30-37)
                30 => style.color = Some(Color::AnsiBlack),
                31 => style.color = Some(Color::AnsiRed),
                32 => style.color = Some(Color::AnsiGreen),
                33 => style.color = Some(Color::AnsiYellow),
                34 => style.color = Some(Color::AnsiBlue),
                35 => style.color = Some(Color::AnsiMagenta),
                36 => style.color = Some(Color::AnsiCyan),
                37 => style.color = Some(Color::AnsiWhite),
                // 亮色前景 (90-97)
                90 => style.color = Some(Color::AnsiBlackBright),
                91 => style.color = Some(Color::AnsiRedBright),
                92 => style.color = Some(Color::AnsiGreenBright),
                93 => style.color = Some(Color::AnsiYellowBright),
                94 => style.color = Some(Color::AnsiBlueBright),
                95 => style.color = Some(Color::AnsiMagentaBright),
                96 => style.color = Some(Color::AnsiCyanBright),
                97 => style.color = Some(Color::AnsiWhiteBright),
                // ANSI 背景色 (40-47)
                40 => style.background = Some(Color::AnsiBlack),
                41 => style.background = Some(Color::AnsiRed),
                42 => style.background = Some(Color::AnsiGreen),
                43 => style.background = Some(Color::AnsiYellow),
                44 => style.background = Some(Color::AnsiBlue),
                45 => style.background = Some(Color::AnsiMagenta),
                46 => style.background = Some(Color::AnsiCyan),
                47 => style.background = Some(Color::AnsiWhite),
                // 亮色背景 (100-107)
                100 => style.background = Some(Color::AnsiBlackBright),
                101 => style.background = Some(Color::AnsiRedBright),
                102 => style.background = Some(Color::AnsiGreenBright),
                103 => style.background = Some(Color::AnsiYellowBright),
                104 => style.background = Some(Color::AnsiBlueBright),
                105 => style.background = Some(Color::AnsiMagentaBright),
                106 => style.background = Some(Color::AnsiCyanBright),
                107 => style.background = Some(Color::AnsiWhiteBright),
                // 256 色或 RGB 前景色
                38 => {
                    if i + 2 < params.len() {
                        if params[i + 1] == "5" {
                            // 256 色: 38;5;N
                            if let Ok(n) = params[i + 2].parse::<u8>() {
                                style.color = Some(Color::Ansi256(n));
                            }
                            i += 2;
                        } else if params[i + 1] == "2" {
                            // RGB: 38;2;R;G;B
                            if i + 4 < params.len() {
                                if let (Ok(r), Ok(g), Ok(b)) = (
                                    params[i + 2].parse::<u8>(),
                                    params[i + 3].parse::<u8>(),
                                    params[i + 4].parse::<u8>(),
                                ) {
                                    style.color = Some(Color::Rgb(r, g, b));
                                }
                                i += 4;
                            }
                        }
                    }
                }
                // 256 色或 RGB 背景色
                48 => {
                    if i + 2 < params.len() {
                        if params[i + 1] == "5" {
                            if let Ok(n) = params[i + 2].parse::<u8>() {
                                style.background = Some(Color::Ansi256(n));
                            }
                            i += 2;
                        } else if params[i + 1] == "2" {
                            if i + 4 < params.len() {
                                if let (Ok(r), Ok(g), Ok(b)) = (
                                    params[i + 2].parse::<u8>(),
                                    params[i + 3].parse::<u8>(),
                                    params[i + 4].parse::<u8>(),
                                ) {
                                    style.background = Some(Color::Rgb(r, g, b));
                                }
                                i += 4;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }

    Some(style)
}

fn render_node(node: &UiNode, options: RenderOptions) -> Vec<String> {
    match node {
        UiNode::Text(text) => vec![render_text(text, options)],
        UiNode::EmptyLine => vec![String::new()],
        UiNode::Box {
            direction,
            padding_left,
            children,
        } => {
            let padding = " ".repeat(*padding_left);
            match direction {
                crate::core::Direction::Column => children
                    .iter()
                    .flat_map(|child| render_node(child, options))
                    .map(|line| format!("{padding}{line}"))
                    .collect(),
                crate::core::Direction::Row => {
                    // 渲染每个子节点的所有行（支持多行并排面板）
                    let children_lines: Vec<Vec<String>> = children
                        .iter()
                        .map(|child| render_node(child, options))
                        .collect();

                    // 计算每个子节点的最大显示宽度（用于列对齐）
                    let column_widths: Vec<usize> = children_lines
                        .iter()
                        .map(|lines| {
                            lines
                                .iter()
                                .map(|line| crate::text_width::text_display_width(line))
                                .max()
                                .unwrap_or(0)
                        })
                        .collect();

                    // 单行优化：如果所有子节点都只有一行，使用列宽填充（修复侧边栏覆盖问题）
                    if children_lines.iter().all(|lines| lines.len() <= 1) {
                        let mut row = String::new();
                        for (child_lines, &col_width) in
                            children_lines.iter().zip(column_widths.iter())
                        {
                            if let Some(line) = child_lines.first() {
                                row.push_str(line);
                                // 补齐到列宽（用空格填充，确保侧边栏从正确位置开始）
                                let line_width = crate::text_width::text_display_width(line);
                                if line_width < col_width {
                                    row.push_str(&" ".repeat(col_width - line_width));
                                }
                            }
                        }
                        return vec![format!("{padding}{row}")];
                    }

                    // 多行并排：对齐到最大行数
                    let max_lines = children_lines
                        .iter()
                        .map(|lines| lines.len())
                        .max()
                        .unwrap_or(0);
                    let mut result = Vec::with_capacity(max_lines);
                    for line_idx in 0..max_lines {
                        let mut row = String::new();
                        for (child_lines, &col_width) in
                            children_lines.iter().zip(column_widths.iter())
                        {
                            if line_idx < child_lines.len() {
                                let line = &child_lines[line_idx];
                                row.push_str(line);
                                // 补齐到列宽（用空格填充，保持列对齐）
                                let line_width = crate::text_width::text_display_width(line);
                                if line_width < col_width {
                                    row.push_str(&" ".repeat(col_width - line_width));
                                }
                            } else {
                                // 该子节点此行为空，用空格填充整列
                                row.push_str(&" ".repeat(col_width));
                            }
                        }
                        result.push(format!("{padding}{row}"));
                    }
                    result
                }
                crate::core::Direction::RowReverse => {
                    // 同 Row，但子节点顺序反转
                    let children_lines: Vec<Vec<String>> = children
                        .iter()
                        .rev()
                        .map(|child| render_node(child, options))
                        .collect();

                    if children_lines.iter().all(|lines| lines.len() <= 1) {
                        let row: String = children_lines
                            .iter()
                            .filter_map(|lines| lines.first().map(|s| s.as_str()))
                            .collect::<Vec<_>>()
                            .join("");
                        return vec![format!("{padding}{row}")];
                    }

                    let column_widths: Vec<usize> = children_lines
                        .iter()
                        .map(|lines| {
                            lines
                                .iter()
                                .map(|line| crate::text_width::text_display_width(line))
                                .max()
                                .unwrap_or(0)
                        })
                        .collect();

                    let max_lines = children_lines
                        .iter()
                        .map(|lines| lines.len())
                        .max()
                        .unwrap_or(0);
                    let mut result = Vec::with_capacity(max_lines);
                    for line_idx in 0..max_lines {
                        let mut row = String::new();
                        for (child_lines, &col_width) in
                            children_lines.iter().zip(column_widths.iter())
                        {
                            if line_idx < child_lines.len() {
                                let line = &child_lines[line_idx];
                                row.push_str(line);
                                let line_width = crate::text_width::text_display_width(line);
                                if line_width < col_width {
                                    row.push_str(&" ".repeat(col_width - line_width));
                                }
                            } else {
                                row.push_str(&" ".repeat(col_width));
                            }
                        }
                        result.push(format!("{padding}{row}"));
                    }
                    result
                }
                crate::core::Direction::ColumnReverse => {
                    let lines: Vec<String> = children
                        .iter()
                        .rev()
                        .flat_map(|child| render_node(child, options))
                        .map(|line| format!("{padding}{line}"))
                        .collect();
                    lines
                }
            }
        }
    }
}

/// 渲染文本节点。
fn render_text(node: &crate::core::TextNode, options: RenderOptions) -> String {
    if !options.ansi {
        return node.text.clone();
    }

    // 获取样式 ANSI
    let ansi = node.style.to_ansi();

    // 处理超链接 (OSC 8 格式)
    let hyperlink_prefix = if let Some(ref link) = node.hyperlink {
        // OSC 8 超链接格式: \x1b]8;;url\x1b\\text\x1b]8;;\x1b\\
        format!("\x1b]8;;{}\x1b\\", link)
    } else {
        String::new()
    };
    let hyperlink_suffix = if node.hyperlink.is_some() {
        // 关闭超链接
        "\x1b]8;;\x1b\\".to_string()
    } else {
        String::new()
    };

    if ansi.is_empty() && hyperlink_prefix.is_empty() {
        node.text.clone()
    } else {
        format!(
            "{ansi}{hyperlink_prefix}{}{hyperlink_suffix}{reset}",
            node.text,
            reset = TextStyle::reset_ansi()
        )
    }
}

/// 帧类型，包含 Screen 和元数据。
#[derive(Debug)]
pub struct Frame {
    /// 屏幕缓冲区。
    pub screen: Screen,
    /// 视口。
    pub viewport: Viewport,
    /// 光标位置。
    pub cursor: (usize, usize),
}

impl Frame {
    /// 创建新帧。
    pub fn new(screen: Screen, viewport: Viewport) -> Self {
        Self {
            screen,
            viewport,
            cursor: (0, 0),
        }
    }
}

/// 创建渲染器函数。
///
/// 对齐 Ink 的 `createRenderer`，返回一个闭包。
pub fn create_renderer(viewport: Viewport, options: RenderOptions) -> impl FnMut(&UiNode) -> Frame {
    let mut renderer = Renderer::new(viewport, options);

    move |node: &UiNode| -> Frame {
        let new_screen = renderer.render_to_screen(node);
        Frame::new(new_screen, viewport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_handles_row_and_column() {
        let node = UiNode::column(vec![
            UiNode::row(vec![UiNode::text("Poem"), UiNode::text("AI")]),
            UiNode::text("ready").with_padding_left(2),
        ]);
        let renderer = Renderer::new(Viewport::new(20, 5).unwrap(), RenderOptions::snapshot());
        assert_eq!(renderer.render(&node), "PoemAI\n  ready");
    }

    #[test]
    fn renderer_ansi_mode() {
        let node = UiNode::styled_text("bold", TextStyle::bold());
        let renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::terminal());
        assert!(renderer.render(&node).starts_with("\x1b[1m"));
    }

    #[test]
    fn renderer_to_screen() {
        let node = UiNode::text("Hello");
        let mut renderer = Renderer::new(Viewport::new(20, 5).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);
        let cell = screen.cell_at(0, 0).unwrap();
        assert_eq!(cell.char, "H");
    }

    #[test]
    fn renderer_to_screen_writes_grapheme_clusters_as_single_cells() {
        let node = UiNode::text("a\u{301}b");
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        let first = screen.cell_at(0, 0).unwrap();
        assert_eq!(first.char, "a\u{301}");
        assert_eq!(first.width, CellWidth::Narrow);
        assert_eq!(screen.cell_at(1, 0).unwrap().char, "b");
    }

    #[test]
    fn renderer_to_screen_writes_wide_graphemes_with_spacer_tail() {
        let node = UiNode::text("你b");
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        let wide = screen.cell_at(0, 0).unwrap();
        assert_eq!(wide.char, "你");
        assert_eq!(wide.width, CellWidth::Wide);
        assert_eq!(screen.cell_at(1, 0).unwrap().width, CellWidth::SpacerTail);
        assert_eq!(screen.cell_at(2, 0).unwrap().char, "b");
    }

    #[test]
    fn renderer_to_screen_writes_zwj_emoji_as_one_wide_cell() {
        let family = "👨‍👩‍👧‍👦";
        let node = UiNode::text(format!("{family}x"));
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        let emoji = screen.cell_at(0, 0).unwrap();
        assert_eq!(emoji.char, family);
        assert_eq!(emoji.width, CellWidth::Wide);
        assert_eq!(screen.cell_at(1, 0).unwrap().width, CellWidth::SpacerTail);
        assert_eq!(screen.cell_at(2, 0).unwrap().char, "x");
    }

    #[test]
    fn diff_render_detects_changes() {
        let node1 = UiNode::text("Hello");
        let node2 = UiNode::text("World");
        let mut renderer = Renderer::new(Viewport::new(20, 5).unwrap(), RenderOptions::snapshot());
        let screen1 = renderer.render_to_screen(&node1);
        let (_screen2, changes) = renderer.diff_render(&screen1, &node2);
        assert!(!changes.is_empty());
    }

    // 每个 grapheme 后跟一个可打印字符，验证 diff_to_ansi 写入的字符总数与
    // 单元格数量一致——即没有“吞掉”任何行首字符。
    fn diff_visible_char_count(prev: &Screen, next: &Screen) -> usize {
        let ansi = diff_to_ansi(prev, next);
        let mut count = 0usize;
        let mut chars = ansi.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                // 跳过 CSI 序列：\x1b[ ... 字母结尾
                if chars.peek() == Some(&'[') {
                    chars.next();
                    while let Some(&p) = chars.peek() {
                        chars.next();
                        if p.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                continue;
            }
            count += 1;
        }
        count
    }

    #[test]
    fn row_diff_clears_moved_and_shortened_spinner() {
        let mut renderer = Renderer::new(Viewport::new(24, 4).unwrap(), RenderOptions::terminal());
        let prev = renderer.render_to_screen_styled(&UiNode::column(vec![
            UiNode::text("⠋ 思考 · 10s"),
            UiNode::text("old"),
        ]));
        let next = renderer.render_to_screen_styled(&UiNode::column(vec![
            UiNode::text(""),
            UiNode::text("⠙ 思考 · 1s"),
        ]));
        let diff = diff_rows_to_ansi(&prev, &next);
        assert!(diff.contains("\x1b[1;1H\x1b[0m\x1b[2K"));
        assert!(diff.contains("\x1b[2;1H\x1b[0m\x1b[2K"));
        assert!(diff_rows_to_ansi(&next, &next).is_empty());
    }

    #[test]
    fn diff_to_ansi_does_not_drop_first_cell_after_wide_char() {
        // “中x” 之后再接窄字符，确保 SpacerTail 被跳过、后续字符不左移覆盖。
        let empty = Screen::new(10, 1, StylePool::new());
        let mut renderer = Renderer::new(Viewport::new(10, 1).unwrap(), RenderOptions::snapshot());
        let next = renderer.render_to_screen_styled(&UiNode::text("中xy"));

        let ansi = diff_to_ansi(&empty, &next);
        // 必须包含全部三个可见字形，一个都不能少（此前 SpacerTail 会吞掉 x）。
        assert!(ansi.contains('中'));
        assert!(ansi.contains('x'));
        assert!(ansi.contains('y'));
    }

    #[test]
    fn diff_to_ansi_writes_every_visible_cell() {
        let empty = Screen::new(12, 1, StylePool::new());
        let mut renderer = Renderer::new(Viewport::new(12, 1).unwrap(), RenderOptions::snapshot());
        let next = renderer.render_to_screen_styled(&UiNode::text("abcdef"));
        // 6 个窄字符 → diff 必须写出恰好 6 个可见字符，无吞字、无多余空格错位。
        assert_eq!(diff_visible_char_count(&empty, &next), 6);
    }

    #[test]
    fn diff_to_ansi_clears_removed_cell_with_space() {
        let mut renderer = Renderer::new(Viewport::new(10, 1).unwrap(), RenderOptions::snapshot());
        let prev = renderer.render_to_screen_styled(&UiNode::text("hello"));
        let next = renderer.render_to_screen_styled(&UiNode::text("hi"));
        // “llo” 被移除的单元格必须被空格覆盖清除，避免残影。
        let ansi = diff_to_ansi(&prev, &next);
        assert!(ansi.contains(' '));
    }

    #[test]
    fn truncate_display_width_works() {
        assert_eq!(truncate_display_width("Hello World", 5), "Hello");
    }

    #[test]
    fn truncate_display_width_preserves_grapheme_boundaries() {
        assert_eq!(truncate_display_width("a\u{301}bc", 1), "a\u{301}");
        assert_eq!(truncate_display_width("👨‍👩‍👧‍👦x", 2), "👨‍👩‍👧‍👦");
        assert_eq!(truncate_display_width("你b", 2), "你");
    }

    #[test]
    fn truncate_display_width_skips_string_width_zero_width_codepoints() {
        assert_eq!(
            truncate_display_width("a\u{00ad}\u{200b}\u{2060}\u{fe0f}\u{e0061}b", 2),
            "a\u{00ad}\u{200b}\u{2060}\u{fe0f}\u{e0061}b"
        );
        assert_eq!(truncate_display_width("\u{0e31}a", 1), "\u{0e31}a");
        assert_eq!(truncate_display_width("\u{0600}a", 1), "\u{0600}a");
    }

    #[test]
    fn renderer_to_screen_skips_string_width_zero_width_codepoint_cells() {
        let node = UiNode::text("a\u{00ad}\u{200b}\u{2060}\u{fe0f}\u{e0061}b");
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        assert_eq!(screen.cell_at(0, 0).unwrap().char, "a");
        assert_eq!(screen.cell_at(1, 0).unwrap().char, "b");
        assert_eq!(screen.cell_at(2, 0).unwrap().char, " ");
    }

    #[test]
    fn truncate_display_width_treats_ansi_csi_as_zero_width() {
        assert_eq!(
            truncate_display_width("red \x1b[31mhot\x1b[0m end", 8),
            "red \x1b[31mhot\x1b[0m "
        );
    }

    #[test]
    fn truncate_display_width_treats_ansi_string_sequences_as_zero_width() {
        assert_eq!(
            truncate_display_width(
                "pre \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ post",
                9
            ),
            "pre \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ "
        );
        assert_eq!(
            truncate_display_width("a\x1bPignored payload\x1b\\bc", 2),
            "a\x1bPignored payload\x1b\\b"
        );
    }

    #[test]
    fn renderer_to_screen_skips_ansi_csi_cells() {
        let node = UiNode::text("red \x1b[31mhot\x1b[0m");
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        assert_eq!(screen.cell_at(0, 0).unwrap().char, "r");
        assert_eq!(screen.cell_at(4, 0).unwrap().char, "h");
        assert_eq!(screen.cell_at(6, 0).unwrap().char, "t");
        assert_eq!(screen.cell_at(7, 0).unwrap().char, " ");
    }

    #[test]
    fn renderer_to_screen_skips_ansi_string_sequence_cells() {
        let node = UiNode::text("pre \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\");
        let mut renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::snapshot());
        let screen = renderer.render_to_screen(&node);

        assert_eq!(screen.cell_at(0, 0).unwrap().char, "p");
        assert_eq!(screen.cell_at(4, 0).unwrap().char, "l");
        assert_eq!(screen.cell_at(7, 0).unwrap().char, "k");
        assert_eq!(screen.cell_at(8, 0).unwrap().char, " ");
    }

    #[test]
    fn render_text_with_hyperlink_in_terminal_mode() {
        use crate::core::TextNode;
        let node = TextNode::with_hyperlink("link", "https://example.com");
        let rendered = render_text(&node, RenderOptions::terminal());
        // 应包含 OSC 8 超链接格式
        assert!(rendered.contains("\x1b]8;;https://example.com\x1b\\"));
        assert!(rendered.contains("link"));
        assert!(rendered.contains("\x1b]8;;\x1b\\"));
    }

    #[test]
    fn render_text_with_hyperlink_in_snapshot_mode() {
        use crate::core::TextNode;
        let node = TextNode::with_hyperlink("link", "https://example.com");
        let rendered = render_text(&node, RenderOptions::snapshot());
        // 快照模式不输出 ANSI，只输出文本
        assert_eq!(rendered, "link");
    }

    #[test]
    fn render_text_with_style_and_hyperlink() {
        use crate::core::TextNode;
        let node = TextNode::styled_with_hyperlink(
            "styled link",
            TextStyle::color(crate::core::Color::AnsiCyan),
            "file:///path/to/file",
        );
        let rendered = render_text(&node, RenderOptions::terminal());
        // 应包含颜色 ANSI
        assert!(rendered.contains("\x1b["));
        // 应包含超链接
        assert!(rendered.contains("\x1b]8;;file:///path/to/file\x1b\\"));
        assert!(rendered.contains("styled link"));
    }

    #[test]
    fn ui_node_hyperlink_render() {
        let node = UiNode::hyperlink("click here", "https://test.org");
        let renderer = Renderer::new(Viewport::new(20, 2).unwrap(), RenderOptions::terminal());
        let rendered = renderer.render(&node);
        assert!(rendered.contains("click here"));
        assert!(rendered.contains("\x1b]8;;https://test.org\x1b\\"));
    }

    #[test]
    fn render_to_screen_styled_preserves_style_id() {
        // 带样式的文本节点应保留 style_id（非 0）
        let node = UiNode::styled_text("Hi", TextStyle::bold());
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);
        let cell = screen.cell_at(0, 0).unwrap();
        assert_eq!(cell.char, "H");
        assert_ne!(
            cell.style_id, 0,
            "styled text should have non-zero style_id"
        );
        // 第二个字符也应有相同 style_id
        let cell2 = screen.cell_at(1, 0).unwrap();
        assert_eq!(cell2.style_id, cell.style_id);
    }

    #[test]
    fn render_to_screen_styled_plain_text_has_zero_style_id() {
        // 普通文本节点应有 style_id = 0
        let node = UiNode::text("plain");
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);
        let cell = screen.cell_at(0, 0).unwrap();
        assert_eq!(cell.char, "p");
        assert_eq!(cell.style_id, 0, "plain text should have zero style_id");
    }

    #[test]
    fn render_to_screen_styled_column_layout() {
        // Column 布局：子节点纵向堆叠，y 坐标正确递增
        let node = UiNode::column(vec![
            UiNode::styled_text("A", TextStyle::bold()),
            UiNode::text("B"),
            UiNode::EmptyLine,
            UiNode::text("C"),
        ]);
        let mut renderer = Renderer::new(Viewport::new(10, 5).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);
        assert_eq!(screen.cell_at(0, 0).unwrap().char, "A");
        assert_eq!(screen.cell_at(0, 1).unwrap().char, "B");
        assert_eq!(screen.cell_at(0, 3).unwrap().char, "C");
    }

    #[test]
    fn render_to_screen_styled_row_layout() {
        // Row 布局：子节点横向排列
        let node = UiNode::row(vec![
            UiNode::styled_text("X", TextStyle::bold()),
            UiNode::text("Y"),
        ]);
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);
        assert_eq!(screen.cell_at(0, 0).unwrap().char, "X");
        assert_eq!(screen.cell_at(1, 0).unwrap().char, "Y");
    }

    #[test]
    fn diff_to_ansi_outputs_changed_cells_only() {
        // 第一帧：空 Screen
        // 第二帧：写入 "AB"
        // diff 应输出两个字符 + 光标移动
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let node = UiNode::text("AB");
        let new_screen = renderer.render_to_screen_styled(&node);

        let empty = Screen::new(10, 2, StylePool::new());
        let output = diff_to_ansi(&empty, &new_screen);

        // 应包含光标定位序列
        assert!(
            output.contains("\x1b[1;1H"),
            "should contain cursor positioning"
        );
        // 应包含字符 A 和 B
        assert!(output.contains('A'));
        assert!(output.contains('B'));
    }

    #[test]
    fn diff_to_ansi_empty_when_no_changes() {
        // 两个相同的 Screen，diff 输出应为空
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let node = UiNode::text("AB");
        let screen1 = renderer.render_to_screen_styled(&node);
        let screen2 = screen1.clone();

        let output = diff_to_ansi(&screen1, &screen2);
        assert!(output.is_empty(), "no changes should produce empty output");
    }

    #[test]
    fn diff_to_ansi_includes_style_transition() {
        // 带样式的文本，diff 输出应包含 ANSI 样式序列
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let node = UiNode::styled_text("X", TextStyle::bold());
        let new_screen = renderer.render_to_screen_styled(&node);

        // 验证 Screen 中的 cell 有非零 style_id
        let cell = new_screen.cell_at(0, 0).expect("cell at 0,0 should exist");
        assert_ne!(
            cell.style_id, 0,
            "styled text cell should have non-zero style_id"
        );

        let empty = Screen::new(10, 2, StylePool::new());
        let output = diff_to_ansi(&empty, &new_screen);
        // 应包含粗体 ANSI 序列 (\x1b[1m)
        assert!(
            output.contains("\x1b[1m"),
            "should contain bold style ANSI, got: {output:?}"
        );
    }

    #[test]
    fn render_to_screen_styled_multi_line_column_no_overlap() {
        // 测试多行 Column 布局不会重叠
        // 这是之前 bug 的核心：count_node_height 对多行文本高度计算错误
        // 新实现用 render_node 生成行，行布局完全正确
        let node = UiNode::column(vec![
            UiNode::text("Line1"),
            UiNode::text("Line2"),
            UiNode::text("Line3"),
        ]);
        let mut renderer = Renderer::new(Viewport::new(20, 10).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);

        // 验证每行在正确的 y 坐标
        assert_eq!(screen.cell_at(0, 0).unwrap().char, "L");
        assert_eq!(screen.cell_at(0, 1).unwrap().char, "L");
        assert_eq!(screen.cell_at(0, 2).unwrap().char, "L");

        // 验证各行的第 5 个字符
        assert_eq!(screen.cell_at(4, 0).unwrap().char, "1");
        assert_eq!(screen.cell_at(4, 1).unwrap().char, "2");
        assert_eq!(screen.cell_at(4, 2).unwrap().char, "3");
    }

    #[test]
    fn render_to_screen_styled_styled_text_preserves_color() {
        // 测试带颜色的文本保留样式
        let node = UiNode::styled_text("Red", TextStyle::color(Color::AnsiRed));
        let mut renderer = Renderer::new(Viewport::new(10, 2).unwrap(), RenderOptions::terminal());
        let screen = renderer.render_to_screen_styled(&node);

        // 验证 Cell 有非零 style_id
        let cell = screen.cell_at(0, 0).unwrap();
        assert_ne!(
            cell.style_id, 0,
            "styled text should have non-zero style_id"
        );

        // 验证 diff_to_ansi 输出包含红色 ANSI
        let empty = Screen::new(10, 2, StylePool::new());
        let output = diff_to_ansi(&empty, &screen);
        assert!(output.contains("\x1b[31m"), "should contain red color ANSI");
    }
}
