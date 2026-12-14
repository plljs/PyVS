//! 屏幕缓冲区。
//!
//! 对齐 Ink 的 `screen.ts`，使用打包的 u64 数组存储单元格数据。
//! 包含字符池、样式池和差异化渲染。

use crate::core::TextStyle;
use std::collections::HashMap;

/// 单元格宽度分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CellWidth {
    /// 窄字符（宽度 1）。
    Narrow = 0,
    /// 宽字符（宽度 2），包含实际字符。
    Wide = 1,
    /// 宽字符的第二个间隔单元格。
    SpacerTail = 2,
    /// 软换行末尾的间隔符。
    SpacerHead = 3,
}

/// 单元格视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// 字符内容。
    pub char: String,
    /// 样式 ID。
    pub style_id: u32,
    /// 单元格宽度。
    pub width: CellWidth,
    /// 超链接。
    pub hyperlink: Option<String>,
}

impl Cell {
    pub fn empty() -> Self {
        Self {
            char: " ".to_string(),
            style_id: 0,
            width: CellWidth::Narrow,
            hyperlink: None,
        }
    }

    pub fn new(ch: &str, style_id: u32, width: CellWidth) -> Self {
        Self {
            char: ch.to_string(),
            style_id,
            width,
            hyperlink: None,
        }
    }
}

/// 矩形区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rectangle {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rectangle {
    pub fn right(&self) -> usize {
        self.x + self.width
    }

    pub fn bottom(&self) -> usize {
        self.y + self.height
    }

    pub fn union(&self, other: &Rectangle) -> Rectangle {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Rectangle {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// 字符池：字符串驻留。
#[derive(Debug, Clone)]
pub struct CharPool {
    strings: Vec<String>,
    map: HashMap<String, u32>,
}

impl CharPool {
    pub fn new() -> Self {
        let mut pool = Self {
            strings: Vec::new(),
            map: HashMap::new(),
        };
        // 索引 0 = 空格，索引 1 = 空字符串（间隔符）
        pool.strings.push(" ".to_string());
        pool.strings.push(String::new());
        pool.map.insert(" ".to_string(), 0);
        pool.map.insert(String::new(), 1);
        pool
    }

    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.map.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.map.insert(s.to_string(), id);
        id
    }

    pub fn get(&self, id: u32) -> &str {
        self.strings
            .get(id as usize)
            .map(|s| s.as_str())
            .unwrap_or(" ")
    }
}

impl Default for CharPool {
    fn default() -> Self {
        Self::new()
    }
}

/// 样式池：ANSI 样式驻留。
#[derive(Debug, Clone)]
pub struct StylePool {
    styles: Vec<String>,
    map: HashMap<String, u32>,
    transition_cache: HashMap<(u32, u32), String>,
}

impl StylePool {
    pub fn new() -> Self {
        let mut pool = Self {
            styles: Vec::new(),
            map: HashMap::new(),
            transition_cache: HashMap::new(),
        };
        // 索引 0 = 无样式
        pool.styles.push(String::new());
        pool.map.insert(String::new(), 0);
        pool
    }

    /// 驻留一个 ANSI 样式字符串，返回 ID。
    pub fn intern(&mut self, style: &str) -> u32 {
        if let Some(&id) = self.map.get(style) {
            return id;
        }
        let id = self.styles.len() as u32;
        self.styles.push(style.to_string());
        self.map.insert(style.to_string(), id);
        id
    }

    /// 驻留一个 TextStyle，返回 ID。
    pub fn intern_style(&mut self, style: &TextStyle) -> u32 {
        let ansi = style.to_ansi();
        if ansi.is_empty() {
            0
        } else {
            self.intern(&ansi)
        }
    }

    /// 获取样式 ANSI 字符串。
    pub fn get(&self, id: u32) -> &str {
        self.styles
            .get(id as usize)
            .map(|s| s.as_str())
            .unwrap_or("")
    }

    /// 获取两个样式之间的过渡 ANSI 序列。
    pub fn transition(&mut self, from_id: u32, to_id: u32) -> String {
        if from_id == to_id {
            return String::new();
        }
        let key = (from_id, to_id);
        if let Some(transition) = self.transition_cache.get(&key) {
            return transition.clone();
        }
        let from_style = self.get(from_id);
        let to_style = self.get(to_id);
        let transition = if to_style.is_empty() {
            "\x1b[0m".to_string()
        } else if from_style.is_empty() {
            to_style.to_string()
        } else {
            format!("\x1b[0m{to_style}")
        };
        self.transition_cache.insert(key, transition.clone());
        transition
    }

    pub fn none_id(&self) -> u32 {
        0
    }
}

impl Default for StylePool {
    fn default() -> Self {
        Self::new()
    }
}

/// 超链接池。
#[derive(Debug, Clone)]
pub struct HyperlinkPool {
    strings: Vec<String>,
    map: HashMap<String, u32>,
}

impl HyperlinkPool {
    pub fn new() -> Self {
        let mut pool = Self {
            strings: Vec::new(),
            map: HashMap::new(),
        };
        pool.strings.push(String::new());
        pool.map.insert(String::new(), 0);
        pool
    }

    pub fn intern(&mut self, link: &str) -> u32 {
        if let Some(&id) = self.map.get(link) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(link.to_string());
        self.map.insert(link.to_string(), id);
        id
    }

    pub fn get(&self, id: u32) -> Option<&str> {
        if id == 0 {
            None
        } else {
            self.strings.get(id as usize).map(|s| s.as_str())
        }
    }
}

impl Default for HyperlinkPool {
    fn default() -> Self {
        Self::new()
    }
}

// ── 打包单元格布局 ──
// 每个单元格用一个 u64 存储：
// 低 32 位：char_id
// 高 32 位：style_id[31:10] | hyperlink_id[9:2] | width[1:0]

const STYLE_SHIFT: u32 = 10;
const HYPERLINK_SHIFT: u32 = 2;
const HYPERLINK_MASK: u32 = 0xFF; // 8 bits
const WIDTH_MASK: u32 = 3; // 2 bits

fn pack_cell(char_id: u32, style_id: u32, hyperlink_id: u32, width: CellWidth) -> u64 {
    let lo = char_id as u64;
    let hi = ((style_id as u64) << STYLE_SHIFT as u64)
        | ((hyperlink_id as u64) << HYPERLINK_SHIFT as u64)
        | (width as u64);
    lo | (hi << 32)
}

fn unpack_char_id(cell: u64) -> u32 {
    cell as u32
}

fn unpack_style_id(cell: u64) -> u32 {
    ((cell >> 32) >> STYLE_SHIFT as u64) as u32
}

fn unpack_hyperlink_id(cell: u64) -> u32 {
    (((cell >> 32) >> HYPERLINK_SHIFT as u64) & HYPERLINK_MASK as u64) as u32
}

fn unpack_width(cell: u64) -> CellWidth {
    match ((cell >> 32) & WIDTH_MASK as u64) as u32 {
        0 => CellWidth::Narrow,
        1 => CellWidth::Wide,
        2 => CellWidth::SpacerTail,
        3 => CellWidth::SpacerHead,
        _ => CellWidth::Narrow,
    }
}

/// 屏幕缓冲区。
///
/// 使用打包的 u64 数组存储单元格，支持 blit、clear、shift 和 diff 操作。
#[derive(Clone)]
pub struct Screen {
    /// 屏幕宽度。
    pub width: usize,
    /// 屏幕高度。
    pub height: usize,
    /// 打包的单元格数据。
    cells: Vec<u64>,
    /// 字符池。
    pub char_pool: CharPool,
    /// 样式池。
    pub style_pool: StylePool,
    /// 超链接池。
    pub hyperlink_pool: HyperlinkPool,
    /// 损坏区域追踪。
    pub damage: Option<Rectangle>,
    /// 每行软换行标记。
    soft_wrap: Vec<u32>,
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screen")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("cells_len", &self.cells.len())
            .field("damage", &self.damage)
            .finish()
    }
}

impl Screen {
    /// 创建屏幕缓冲区。
    pub fn new(width: usize, height: usize, style_pool: StylePool) -> Self {
        let size = width * height;
        Self {
            width,
            height,
            cells: vec![0u64; size],
            char_pool: CharPool::new(),
            style_pool,
            hyperlink_pool: HyperlinkPool::new(),
            damage: None,
            soft_wrap: vec![0u32; height],
        }
    }

    /// 重用屏幕缓冲区。
    pub fn reset(&mut self, width: usize, height: usize) {
        let size = width * height;
        if self.cells.len() < size {
            self.cells.resize(size, 0);
        } else {
            self.cells[..size].fill(0);
        }
        self.width = width;
        self.height = height;
        if self.soft_wrap.len() < height {
            self.soft_wrap.resize(height, 0);
        } else {
            self.soft_wrap[..height].fill(0);
        }
        self.damage = None;
    }

    /// 获取指定位置的单元格视图。
    pub fn cell_at(&self, x: usize, y: usize) -> Option<Cell> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = y * self.width + x;
        let packed = self.cells[idx];
        let char_id = unpack_char_id(packed);
        let style_id = unpack_style_id(packed);
        let hyperlink_id = unpack_hyperlink_id(packed);
        let width = unpack_width(packed);

        Some(Cell {
            char: self.char_pool.get(char_id).to_string(),
            style_id,
            width,
            hyperlink: self.hyperlink_pool.get(hyperlink_id).map(|s| s.to_string()),
        })
    }

    /// 设置指定位置的样式而不改变字符宽度或相邻宽字符单元。
    pub fn set_cell_style_at(&mut self, x: usize, y: usize, style_id: u32) {
        let Some(cell) = self.cell_at(x, y) else {
            return;
        };
        let styled = Cell {
            char: cell.char,
            style_id,
            width: cell.width,
            hyperlink: cell.hyperlink,
        };
        let idx = y * self.width + x;
        let char_id = self.char_pool.intern(&styled.char);
        let hyperlink_id = styled
            .hyperlink
            .as_deref()
            .map(|link| self.hyperlink_pool.intern(link))
            .unwrap_or(0);
        self.cells[idx] = pack_cell(char_id, styled.style_id, hyperlink_id, styled.width);
        self.expand_damage(x, y);
    }

    /// 设置指定位置的单元格。
    pub fn set_cell_at(&mut self, x: usize, y: usize, cell: &Cell) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = y * self.width + x;

        // 清理宽字符覆盖
        let prev_width = unpack_width(self.cells[idx]);
        if prev_width == CellWidth::Wide && cell.width != CellWidth::Wide && x + 1 < self.width {
            let spacer_idx = idx + 1;
            if unpack_width(self.cells[spacer_idx]) == CellWidth::SpacerTail {
                self.cells[spacer_idx] = pack_cell(0, 0, 0, CellWidth::Narrow);
            }
        }

        let char_id = self.char_pool.intern(&cell.char);
        let hyperlink_id = if let Some(ref link) = cell.hyperlink {
            self.hyperlink_pool.intern(link)
        } else {
            0
        };

        self.cells[idx] = pack_cell(char_id, cell.style_id, hyperlink_id, cell.width);

        // 宽字符自动创建 SpacerTail
        if cell.width == CellWidth::Wide && x + 1 < self.width {
            let spacer_idx = idx + 1;
            let spacer_char_id = self.char_pool.intern("");
            self.cells[spacer_idx] = pack_cell(spacer_char_id, 0, 0, CellWidth::SpacerTail);
        }

        // 更新损坏区域
        self.expand_damage(x, y);
        if cell.width == CellWidth::Wide && x + 1 < self.width {
            self.expand_damage(x + 1, y);
        }
    }

    fn expand_damage(&mut self, x: usize, y: usize) {
        let rect = Rectangle {
            x,
            y,
            width: 1,
            height: 1,
        };
        self.damage = Some(match self.damage {
            Some(ref d) => d.union(&rect),
            None => rect,
        });
    }

    /// 标记整个屏幕为损坏区域，但不修改单元格内容。
    ///
    /// 用于首帧、resize 和布局阶段切换后的完整重绘。零尺寸屏幕没有
    /// 有效区域，因此保持 `damage = None`，避免生成越界差分。
    pub fn mark_full_damage(&mut self) {
        self.damage = if self.width == 0 || self.height == 0 {
            None
        } else {
            Some(Rectangle {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            })
        };
    }

    /// 批量清除矩形区域。
    pub fn clear_region(&mut self, x: usize, y: usize, width: usize, height: usize) {
        let start_x = x.min(self.width);
        let start_y = y.min(self.height);
        let end_x = (x + width).min(self.width);
        let end_y = (y + height).min(self.height);

        for row in start_y..end_y {
            for col in start_x..end_x {
                let idx = row * self.width + col;
                self.cells[idx] = 0;
            }
        }

        let damage_rect = Rectangle {
            x: start_x,
            y: start_y,
            width: end_x - start_x,
            height: end_y - start_y,
        };
        self.damage = Some(match self.damage {
            Some(ref d) => d.union(&damage_rect),
            None => damage_rect,
        });
    }

    /// 批量复制矩形区域（blit）。
    #[allow(clippy::too_many_arguments)]
    pub fn blit_from(
        &mut self,
        src: &Screen,
        src_x: usize,
        src_y: usize,
        dst_x: usize,
        dst_y: usize,
        width: usize,
        height: usize,
    ) {
        for row in 0..height {
            let src_row = src_y + row;
            let dst_row = dst_y + row;
            if src_row >= src.height || dst_row >= self.height {
                continue;
            }
            for col in 0..width {
                let src_col = src_x + col;
                let dst_col = dst_x + col;
                if src_col >= src.width || dst_col >= self.width {
                    continue;
                }
                let src_idx = src_row * src.width + src_col;
                let dst_idx = dst_row * self.width + dst_col;
                self.cells[dst_idx] = src.cells[src_idx];
            }
        }

        let damage_rect = Rectangle {
            x: dst_x,
            y: dst_y,
            width,
            height,
        };
        self.damage = Some(match self.damage {
            Some(ref d) => d.union(&damage_rect),
            None => damage_rect,
        });
    }

    /// 平移行（滚动）。
    pub fn shift_rows(&mut self, top: usize, bottom: usize, n: isize) {
        if n == 0 || top >= self.height || bottom >= self.height || top > bottom {
            return;
        }
        let w = self.width;
        let abs_n = n.unsigned_abs();

        if abs_n > bottom - top {
            // 清空整个区域
            for row in top..=bottom {
                let start = row * w;
                self.cells[start..start + w].fill(0);
            }
            let damage_rect = Rectangle {
                x: 0,
                y: top,
                width: w,
                height: bottom - top + 1,
            };
            self.damage = Some(match self.damage {
                Some(ref existing) => existing.union(&damage_rect),
                None => damage_rect,
            });
            return;
        }

        if n > 0 {
            // 向上平移
            let n = n as usize;
            for row in top..=(bottom - n) {
                let src_start = (row + n) * w;
                let dst_start = row * w;
                self.cells.copy_within(src_start..src_start + w, dst_start);
            }
            // 清空底部
            for row in (bottom - n + 1)..=bottom {
                let start = row * w;
                self.cells[start..start + w].fill(0);
            }
        } else {
            // 向下平移
            let n = abs_n;
            for row in ((top + n)..=bottom).rev() {
                let src_start = (row - n) * w;
                let dst_start = row * w;
                self.cells.copy_within(src_start..src_start + w, dst_start);
            }
            for row in top..(top + n) {
                let start = row * w;
                self.cells[start..start + w].fill(0);
            }
        }

        let damage_rect = Rectangle {
            x: 0,
            y: top,
            width: w,
            height: bottom - top + 1,
        };
        self.damage = Some(match self.damage {
            Some(ref existing) => existing.union(&damage_rect),
            None => damage_rect,
        });
    }
}

/// 差异回调类型。
pub type DiffCallback<'a> = dyn FnMut(usize, usize, Option<&Cell>, Option<&Cell>) + 'a;

/// 比较两个屏幕之间的差异。
pub fn diff_each<'a>(prev: &Screen, next: &Screen, cb: &mut DiffCallback<'a>) {
    let max_width = prev.width.max(next.width);
    let max_height = prev.height.max(next.height);

    let region = match (&prev.damage, &next.damage) {
        (Some(p), Some(n)) => p.union(n),
        (Some(p), None) => *p,
        (None, Some(n)) => *n,
        (None, None) => Rectangle {
            x: 0,
            y: 0,
            width: max_width,
            height: max_height,
        },
    };

    let start_x = region.x;
    let start_y = region.y;
    let end_x = (region.x + region.width).min(max_width);
    let end_y = (region.y + region.height).min(max_height);

    for y in start_y..end_y {
        for x in start_x..end_x {
            let prev_cell = if y < prev.height && x < prev.width {
                prev.cell_at(x, y)
            } else {
                None
            };
            let next_cell = if y < next.height && x < next.width {
                next.cell_at(x, y)
            } else {
                None
            };

            if prev_cell != next_cell {
                cb(x, y, prev_cell.as_ref(), next_cell.as_ref());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_pool_intern() {
        let mut pool = CharPool::new();
        assert_eq!(pool.intern(" "), 0);
        assert_eq!(pool.intern(""), 1);
        assert_eq!(pool.intern("a"), 2);
        assert_eq!(pool.intern("a"), 2);
        assert_eq!(pool.get(2), "a");
    }

    #[test]
    fn style_pool_intern() {
        let mut pool = StylePool::new();
        assert_eq!(pool.intern(""), 0);
        let id = pool.intern("\x1b[1m");
        assert_eq!(id, 1);
        assert_eq!(pool.get(id), "\x1b[1m");
    }

    #[test]
    fn style_pool_transition() {
        let mut pool = StylePool::new();
        let bold_id = pool.intern("\x1b[1m");
        let reset_id = pool.intern("");
        let transition = pool.transition(bold_id, reset_id);
        assert_eq!(transition, "\x1b[0m");
    }

    #[test]
    fn screen_set_and_get_cell() {
        let mut screen = Screen::new(10, 5, StylePool::new());
        let cell = Cell::new("A", 0, CellWidth::Narrow);
        screen.set_cell_at(2, 1, &cell);
        let got = screen.cell_at(2, 1).unwrap();
        assert_eq!(got.char, "A");
    }

    #[test]
    fn mark_full_damage_covers_viewport_without_changing_cells() {
        let mut screen = Screen::new(10, 5, StylePool::new());
        let cell = Cell::new("A", 0, CellWidth::Narrow);
        screen.set_cell_at(2, 1, &cell);
        screen.damage = None;

        screen.mark_full_damage();

        assert_eq!(screen.cell_at(2, 1).unwrap().char, "A");
        assert_eq!(
            screen.damage,
            Some(Rectangle {
                x: 0,
                y: 0,
                width: 10,
                height: 5,
            })
        );
    }

    #[test]
    fn mark_full_damage_keeps_zero_sized_screen_undamaged() {
        let mut screen = Screen::new(0, 0, StylePool::new());

        screen.mark_full_damage();

        assert_eq!(screen.damage, None);
    }

    #[test]
    fn screen_wide_char_creates_spacer() {
        let mut screen = Screen::new(10, 5, StylePool::new());
        let cell = Cell::new("中", 0, CellWidth::Wide);
        screen.set_cell_at(3, 1, &cell);
        let spacer = screen.cell_at(4, 1).unwrap();
        assert_eq!(spacer.width, CellWidth::SpacerTail);
    }

    #[test]
    fn screen_clear_region() {
        let mut screen = Screen::new(10, 5, StylePool::new());
        let cell = Cell::new("X", 0, CellWidth::Narrow);
        screen.set_cell_at(2, 1, &cell);
        screen.clear_region(1, 0, 4, 3);
        let got = screen.cell_at(2, 1).unwrap();
        assert_eq!(got.char, " ");
    }

    #[test]
    fn screen_diff_detects_change() {
        let prev = Screen::new(5, 3, StylePool::new());
        let mut next = Screen::new(5, 3, StylePool::new());
        let cell = Cell::new("X", 0, CellWidth::Narrow);
        next.set_cell_at(2, 1, &cell);

        let mut changes = Vec::new();
        diff_each(&prev, &next, &mut |x, y, _old, new| {
            changes.push((x, y, new.map(|c| c.char.clone())));
        });
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, 2);
        assert_eq!(changes[0].1, 1);
    }

    #[test]
    fn screen_shift_rows_up() {
        let mut screen = Screen::new(5, 5, StylePool::new());
        let cell = Cell::new("A", 0, CellWidth::Narrow);
        screen.set_cell_at(0, 3, &cell); // Put A at row 3
        screen.shift_rows(0, 4, 1); // Shift up by 1
        let got = screen.cell_at(0, 2).unwrap(); // A should now be at row 2
        assert_eq!(got.char, "A");
        // Row 4 should be cleared
        let cleared = screen.cell_at(0, 4).unwrap();
        assert_eq!(cleared.char, " ");
    }

    #[test]
    fn rectangle_union() {
        let a = Rectangle {
            x: 0,
            y: 0,
            width: 5,
            height: 3,
        };
        let b = Rectangle {
            x: 3,
            y: 2,
            width: 4,
            height: 4,
        };
        let u = a.union(&b);
        assert_eq!(u.x, 0);
        assert_eq!(u.y, 0);
        assert_eq!(u.width, 7);
        assert_eq!(u.height, 6);
    }
}
