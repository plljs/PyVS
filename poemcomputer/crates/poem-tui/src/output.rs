//! 输出操作收集器。
//!
//! 对齐 Ink 的 `output.ts`，收集 write/blit/clear/clip 操作，
//! 然后批量应用到 Screen 缓冲区。

use crate::screen::{Cell, CellWidth, Rectangle, Screen};

/// 剪裁区域。
#[derive(Debug, Clone)]
pub struct Clip {
    pub x1: Option<usize>,
    pub x2: Option<usize>,
    pub y1: Option<usize>,
    pub y2: Option<usize>,
}

impl Clip {
    /// 与另一个剪裁区域取交集。
    pub fn intersect(&self, other: &Clip) -> Clip {
        Clip {
            x1: max_opt(self.x1, other.x1),
            x2: min_opt(self.x2, other.x2),
            y1: max_opt(self.y1, other.y1),
            y2: min_opt(self.y2, other.y2),
        }
    }
}

fn max_opt(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn min_opt(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

/// 输出操作。
#[derive(Debug)]
pub enum Operation {
    /// 写入文本。
    Write { x: usize, y: usize, text: String },
    /// Blit 源屏幕区域。
    Blit {
        src_index: usize,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    },
    /// 清除区域。
    Clear { region: Rectangle },
    /// 剪裁。
    Clip(Clip),
    /// 取消剪裁。
    Unclip,
    /// 行平移。
    Shift { top: usize, bottom: usize, n: isize },
}

/// 输出收集器。
///
/// 收集渲染操作，然后应用到 Screen 缓冲区。
pub struct Output {
    /// 输出宽度。
    pub width: usize,
    /// 输出高度。
    pub height: usize,
    /// 操作列表。
    operations: Vec<Operation>,
    /// 引用的源屏幕列表。
    source_screens: Vec<Screen>,
}

impl Output {
    /// 创建输出收集器。
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            operations: Vec::new(),
            source_screens: Vec::new(),
        }
    }

    /// 重用输出收集器。
    pub fn reset(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.operations.clear();
    }

    /// 写入文本到指定位置。
    pub fn write(&mut self, x: usize, y: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        self.operations.push(Operation::Write {
            x,
            y,
            text: text.to_string(),
        });
    }

    /// Blit 源屏幕区域。
    pub fn blit(&mut self, src: Screen, x: usize, y: usize, width: usize, height: usize) {
        let index = self.source_screens.len();
        self.source_screens.push(src);
        self.operations.push(Operation::Blit {
            src_index: index,
            x,
            y,
            width,
            height,
        });
    }

    /// 清除矩形区域。
    pub fn clear(&mut self, region: Rectangle) {
        self.operations.push(Operation::Clear { region });
    }

    /// 平移行。
    pub fn shift(&mut self, top: usize, bottom: usize, n: isize) {
        self.operations.push(Operation::Shift { top, bottom, n });
    }

    /// 设置剪裁区域。
    pub fn clip(&mut self, clip: Clip) {
        self.operations.push(Operation::Clip(clip));
    }

    /// 取消剪裁。
    pub fn unclip(&mut self) {
        self.operations.push(Operation::Unclip);
    }

    /// 应用所有操作到 Screen 缓冲区。
    pub fn apply(&mut self, screen: &mut Screen) {
        let mut clips: Vec<Clip> = Vec::new();

        // 先处理 clear 操作标记损坏区域
        for op in &self.operations {
            if let Operation::Clear { region } = op {
                let start_x = region.x.min(screen.width);
                let start_y = region.y.min(screen.height);
                let end_x = region.right().min(screen.width);
                let end_y = region.bottom().min(screen.height);
                if start_x < end_x && start_y < end_y {
                    // 实际清除单元格
                    screen.clear_region(start_x, start_y, end_x - start_x, end_y - start_y);
                    let damage = Rectangle {
                        x: start_x,
                        y: start_y,
                        width: end_x - start_x,
                        height: end_y - start_y,
                    };
                    screen.damage = Some(match screen.damage {
                        Some(ref d) => d.union(&damage),
                        None => damage,
                    });
                }
            }
        }

        for op in &self.operations {
            match op {
                Operation::Clear { .. } => {
                    // 已在上面处理
                }
                Operation::Clip(clip) => {
                    let new_clip = match clips.last() {
                        Some(parent) => parent.intersect(clip),
                        None => clip.clone(),
                    };
                    clips.push(new_clip);
                }
                Operation::Unclip => {
                    clips.pop();
                }
                Operation::Shift { top, bottom, n } => {
                    screen.shift_rows(*top, *bottom, *n);
                }
                Operation::Blit {
                    src_index,
                    x,
                    y,
                    width,
                    height,
                } => {
                    if let Some(src) = self.source_screens.get(*src_index) {
                        let clip = clips.last();
                        let clip_x1 = clip.and_then(|c| c.x1).unwrap_or(0);
                        let clip_y1 = clip.and_then(|c| c.y1).unwrap_or(0);
                        let clip_x2 = clip.and_then(|c| c.x2).unwrap_or(screen.width);
                        let clip_y2 = clip.and_then(|c| c.y2).unwrap_or(screen.height);

                        let start_x = *x.max(&clip_x1);
                        let start_y = *y.max(&clip_y1);
                        let end_x = (x + width).min(clip_x2).min(screen.width);
                        let end_y = (y + height).min(clip_y2).min(screen.height);

                        if start_x < end_x && start_y < end_y {
                            screen.blit_from(
                                src,
                                start_x - x,
                                start_y - y,
                                start_x,
                                start_y,
                                end_x - start_x,
                                end_y - start_y,
                            );
                        }
                    }
                }
                Operation::Write { x, y, text } => {
                    let lines: Vec<&str> = text.split('\n').collect();
                    let clip = clips.last();

                    for (offset_y, line) in lines.iter().enumerate() {
                        let line_y = y + offset_y;
                        if line_y >= screen.height {
                            break;
                        }

                        // 垂直剪裁
                        if let Some(c) = clip {
                            if let Some(y1) = c.y1
                                && line_y < y1
                            {
                                continue;
                            }
                            if let Some(y2) = c.y2
                                && line_y >= y2
                            {
                                break;
                            }
                        }

                        let chars = self.get_chars(line);
                        let mut x_offset = 0usize;

                        for ch in &chars {
                            let cell_x = x + x_offset;
                            if cell_x >= screen.width {
                                break;
                            }

                            // 水平剪裁
                            if let Some(c) = clip {
                                if let Some(x1) = c.x1
                                    && cell_x < x1
                                {
                                    x_offset += 1;
                                    continue;
                                }
                                if let Some(x2) = c.x2
                                    && cell_x >= x2
                                {
                                    break;
                                }
                            }

                            let width = unicode_width::UnicodeWidthChar::width(
                                ch.as_str().chars().next().unwrap_or(' '),
                            )
                            .unwrap_or(1);
                            let cell_width = if width >= 2 {
                                CellWidth::Wide
                            } else {
                                CellWidth::Narrow
                            };

                            let cell = Cell::new(ch, 0, cell_width);
                            screen.set_cell_at(cell_x, line_y, &cell);
                            x_offset += width;
                        }
                    }
                }
            }
        }
    }

    fn get_chars(&self, line: &str) -> Vec<String> {
        line.chars().map(|c| c.to_string()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::StylePool;

    #[test]
    fn output_write_to_screen() {
        let mut screen = Screen::new(20, 5, StylePool::new());
        let mut output = Output::new(20, 5);
        output.write(2, 1, "Hi");
        output.apply(&mut screen);

        let cell = screen.cell_at(2, 1).unwrap();
        assert_eq!(cell.char, "H");
        let cell = screen.cell_at(3, 1).unwrap();
        assert_eq!(cell.char, "i");
    }

    #[test]
    fn output_clip_prevents_writing_outside() {
        let mut screen = Screen::new(20, 5, StylePool::new());
        let mut output = Output::new(20, 5);
        output.clip(Clip {
            x1: Some(5),
            x2: Some(10),
            y1: Some(0),
            y2: Some(5),
        });
        output.write(3, 1, "HelloWorld");
        output.unclip();
        output.apply(&mut screen);

        // 位置 3 和 4 被剪裁掉了
        let cell = screen.cell_at(3, 1).unwrap();
        assert_eq!(cell.char, " ");
        // 位置 5 开始可见
        let cell = screen.cell_at(5, 1).unwrap();
        assert_eq!(cell.char, "l");
    }

    #[test]
    fn output_clear_region() {
        let mut screen = Screen::new(20, 5, StylePool::new());
        let cell = Cell::new("X", 0, CellWidth::Narrow);
        screen.set_cell_at(5, 2, &cell);

        let mut output = Output::new(20, 5);
        output.clear(Rectangle {
            x: 3,
            y: 1,
            width: 5,
            height: 3,
        });
        output.apply(&mut screen);

        let cell = screen.cell_at(5, 2).unwrap();
        assert_eq!(cell.char, " ");
    }

    #[test]
    fn clip_intersect() {
        let a = Clip {
            x1: Some(0),
            x2: Some(20),
            y1: Some(0),
            y2: Some(10),
        };
        let b = Clip {
            x1: Some(5),
            x2: Some(15),
            y1: Some(3),
            y2: Some(8),
        };
        let c = a.intersect(&b);
        assert_eq!(c.x1, Some(5));
        assert_eq!(c.x2, Some(15));
        assert_eq!(c.y1, Some(3));
        assert_eq!(c.y2, Some(8));
    }
}
