use crate::{SelectOption, TextStyle, TuiColor, TuiError, UiNode, select};
use poem_i18n::t;
#[cfg(test)]
use std::cell::RefCell;
use std::cmp::min;
#[cfg(not(test))]
use std::sync::{Mutex, OnceLock};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const KILL_RING_MAX_SIZE: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct KillRingState {
    ring: Vec<String>,
    index: usize,
    last_action_was_kill: bool,
    last_yank_start: usize,
    last_yank_len: usize,
    last_action_was_yank: bool,
}

#[cfg(not(test))]
static KILL_RING: OnceLock<Mutex<KillRingState>> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_KILL_RING: RefCell<KillRingState> = RefCell::new(KillRingState::default());
}

#[cfg(not(test))]
fn kill_ring() -> &'static Mutex<KillRingState> {
    KILL_RING.get_or_init(|| Mutex::new(KillRingState::default()))
}

#[cfg(not(test))]
fn with_kill_ring_mut<R>(f: impl FnOnce(&mut KillRingState) -> R) -> R {
    let mut state = match kill_ring().lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut state)
}

#[cfg(test)]
fn with_kill_ring_mut<R>(f: impl FnOnce(&mut KillRingState) -> R) -> R {
    TEST_KILL_RING.with(|state| f(&mut state.borrow_mut()))
}

#[cfg(not(test))]
fn with_kill_ring<R>(f: impl FnOnce(&KillRingState) -> R) -> R {
    let state = match kill_ring().lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&state)
}

#[cfg(test)]
fn with_kill_ring<R>(f: impl FnOnce(&KillRingState) -> R) -> R {
    TEST_KILL_RING.with(|state| f(&state.borrow()))
}

fn push_to_kill_ring(text: String, direction: KillDirection) {
    if text.is_empty() {
        return;
    }

    with_kill_ring_mut(|state| {
        if state.last_action_was_kill && !state.ring.is_empty() {
            match direction {
                KillDirection::Prepend => state.ring[0].insert_str(0, &text),
                KillDirection::Append => state.ring[0].push_str(&text),
            }
        } else {
            state.ring.insert(0, text);
            if state.ring.len() > KILL_RING_MAX_SIZE {
                state.ring.pop();
            }
        }
        state.last_action_was_kill = true;
        state.last_action_was_yank = false;
    });
}

fn reset_kill_accumulation() {
    with_kill_ring_mut(|state| state.last_action_was_kill = false);
}

fn get_last_kill() -> String {
    with_kill_ring(|state| state.ring.first().cloned().unwrap_or_default())
}

fn record_yank(start: usize, len: usize) {
    with_kill_ring_mut(|state| {
        state.last_yank_start = start;
        state.last_yank_len = len;
        state.last_action_was_yank = true;
        state.index = 0;
    });
}

fn yank_pop() -> Option<(String, usize, usize)> {
    with_kill_ring_mut(|state| {
        if !state.last_action_was_yank || state.ring.len() <= 1 {
            return None;
        }
        state.index = (state.index + 1) % state.ring.len();
        let text = state.ring[state.index].clone();
        Some((text, state.last_yank_start, state.last_yank_len))
    })
}

fn update_yank_len(len: usize) {
    with_kill_ring_mut(|state| state.last_yank_len = len);
}

fn reset_yank_state() {
    with_kill_ring_mut(|state| state.last_action_was_yank = false);
}

fn is_kill_key(event: &KeyEvent) -> bool {
    matches!(
        event.code,
        KeyCode::Char('k') | KeyCode::Char('u') | KeyCode::Char('w')
            if event.modifiers.ctrl
    ) || matches!(event.code, KeyCode::Backspace if event.modifiers.alt)
        || matches!(event.code, KeyCode::Delete if event.modifiers.alt)
}

fn is_yank_key(event: &KeyEvent) -> bool {
    matches!(event.code, KeyCode::Char('y') if event.modifiers.ctrl || event.modifiers.alt)
}

#[cfg(test)]
fn clear_kill_ring_for_tests() {
    with_kill_ring_mut(|state| *state = KillRingState::default());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KillDirection {
    Prepend,
    Append,
}

/// 按键代码。
///
/// 该枚举覆盖旧 `parse-keypress.ts` 和文本输入层最常用的终端按键。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// 普通字符。
    Char(char),
    /// 回车键。
    Enter,
    /// 转义键。
    Escape,
    /// 退格键。
    Backspace,
    /// 删除键。
    Delete,
    /// 左方向键。
    Left,
    /// 右方向键。
    Right,
    /// 上方向键。
    Up,
    /// 下方向键。
    Down,
    /// Home 键。
    Home,
    /// End 键。
    End,
    /// PageUp 键。
    PageUp,
    /// PageDown 键。
    PageDown,
    /// Tab 键。
    Tab,
}

/// 按键修饰符。
///
/// 该结构表达 Ctrl、Alt/Meta 和 Shift 组合键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct KeyModifiers {
    /// 是否按下 Ctrl。
    pub ctrl: bool,
    /// 是否按下 Alt 或 Meta。
    pub alt: bool,
    /// 是否按下 Shift。
    pub shift: bool,
}

/// 按键事件。
///
/// 该结构是 Rust TUI 内部键盘事件，不依赖真实 stdin。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    /// 按键代码。
    pub code: KeyCode,
    /// 修饰符状态。
    pub modifiers: KeyModifiers,
    /// 原始输入序列。
    pub raw: String,
}

impl KeyEvent {
    /// 构造无修饰符按键事件。
    ///
    /// `code` 是按键代码；返回值用于测试和离屏交互状态机。
    pub fn plain(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::default(),
            raw: String::new(),
        }
    }

    /// 构造字符按键事件。
    ///
    /// `ch` 是输入字符；返回值会保留原始字符文本。
    pub fn char(ch: char) -> Self {
        Self {
            code: KeyCode::Char(ch),
            modifiers: KeyModifiers::default(),
            raw: ch.to_string(),
        }
    }
}

/// 从 crossterm 键盘事件构造内部事件，并补一个规范化 raw 序列。
///
/// crossterm 已经消费了真实 stdin 字节，无法在这里恢复终端原始输入。
/// 这个函数生成旧 `ParsedKey.sequence/raw` 的常见等价形态，避免真实终端
/// 路径把 raw 留空后破坏依赖 raw/sequence 的上层逻辑。
pub fn crossterm_key_to_key_event(key: crossterm::event::KeyEvent) -> KeyEvent {
    use crossterm::event::{KeyCode as CtKeyCode, KeyModifiers as CtKeyModifiers};

    let code = match key.code {
        CtKeyCode::Char(c) => KeyCode::Char(c),
        CtKeyCode::Enter => KeyCode::Enter,
        CtKeyCode::Esc => KeyCode::Escape,
        CtKeyCode::Backspace => KeyCode::Backspace,
        CtKeyCode::Delete => KeyCode::Delete,
        CtKeyCode::Left => KeyCode::Left,
        CtKeyCode::Right => KeyCode::Right,
        CtKeyCode::Up => KeyCode::Up,
        CtKeyCode::Down => KeyCode::Down,
        CtKeyCode::Home => KeyCode::Home,
        CtKeyCode::End => KeyCode::End,
        CtKeyCode::PageUp => KeyCode::PageUp,
        CtKeyCode::PageDown => KeyCode::PageDown,
        CtKeyCode::Tab => KeyCode::Tab,
        CtKeyCode::BackTab => KeyCode::Tab,
        _ => KeyCode::Char('?'),
    };

    let modifiers = KeyModifiers {
        ctrl: key.modifiers.contains(CtKeyModifiers::CONTROL),
        alt: key.modifiers.contains(CtKeyModifiers::ALT),
        shift: key.modifiers.contains(CtKeyModifiers::SHIFT),
    };
    let raw = normalized_crossterm_raw(&code, modifiers);

    KeyEvent {
        code,
        modifiers,
        raw,
    }
}

fn normalized_crossterm_raw(code: &KeyCode, modifiers: KeyModifiers) -> String {
    match code {
        KeyCode::Char(c) => {
            let mut raw = if modifiers.ctrl {
                ctrl_char_raw(*c).unwrap_or_else(|| c.to_string())
            } else {
                c.to_string()
            };
            if modifiers.alt {
                raw.insert(0, '\u{1b}');
            }
            raw
        }
        KeyCode::Enter => {
            if modifiers.shift {
                "\u{1b}[13;2u".to_string()
            } else {
                "\r".to_string()
            }
        }
        KeyCode::Escape => "\u{1b}".to_string(),
        KeyCode::Backspace => {
            if modifiers.alt {
                "\u{1b}\u{7f}".to_string()
            } else {
                "\u{7f}".to_string()
            }
        }
        KeyCode::Delete => "\u{1b}[3~".to_string(),
        KeyCode::Left => "\u{1b}[D".to_string(),
        KeyCode::Right => "\u{1b}[C".to_string(),
        KeyCode::Up => "\u{1b}[A".to_string(),
        KeyCode::Down => "\u{1b}[B".to_string(),
        KeyCode::Home => "\u{1b}[H".to_string(),
        KeyCode::End => "\u{1b}[F".to_string(),
        KeyCode::PageUp => "\u{1b}[5~".to_string(),
        KeyCode::PageDown => "\u{1b}[6~".to_string(),
        KeyCode::Tab => {
            if modifiers.shift {
                "\u{1b}[Z".to_string()
            } else {
                "\t".to_string()
            }
        }
    }
}

fn ctrl_char_raw(c: char) -> Option<String> {
    let lower = c.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        let byte = lower as u8 - b'a' + 1;
        Some((byte as char).to_string())
    } else if c == ' ' {
        Some('\0'.to_string())
    } else {
        None
    }
}

/// 解析单个终端按键序列。
///
/// `sequence` 是终端输入字节按 UTF-8 转换后的文本；返回值是常用按键事件。
/// 该函数覆盖旧 UI 高频路径，不尝试解析鼠标、终端查询响应或粘贴边界。
pub fn parse_key_sequence(sequence: &str) -> Option<KeyEvent> {
    if let Some(event) = parse_csi_u_key_sequence(sequence) {
        return Some(event);
    }
    if let Some(event) = parse_modify_other_keys_sequence(sequence) {
        return Some(event);
    }

    let code = match sequence {
        "\r" | "\n" => KeyCode::Enter,
        "\u{1b}" => KeyCode::Escape,
        "\u{7f}" | "\u{8}" => KeyCode::Backspace,
        "\t" => KeyCode::Tab,
        "\u{1b}[A" => KeyCode::Up,
        "\u{1b}[B" => KeyCode::Down,
        "\u{1b}[C" => KeyCode::Right,
        "\u{1b}[D" => KeyCode::Left,
        "\u{1b}[H" | "\u{1b}[1~" => KeyCode::Home,
        "\u{1b}[F" | "\u{1b}[4~" => KeyCode::End,
        "\u{1b}[3~" => KeyCode::Delete,
        "\u{1b}[5~" => KeyCode::PageUp,
        "\u{1b}[6~" => KeyCode::PageDown,
        _ => {
            let mut chars = sequence.chars();
            let first = chars.next()?;
            if chars.next().is_none() && !first.is_control() {
                KeyCode::Char(first)
            } else if sequence.len() == 1 {
                let byte = sequence.as_bytes()[0];
                if (1..=26).contains(&byte) {
                    KeyCode::Char((b'a' + byte - 1) as char)
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };
    let modifiers = if sequence.len() == 1 {
        let byte = sequence.as_bytes()[0];
        KeyModifiers {
            ctrl: (1..=26).contains(&byte),
            alt: false,
            shift: false,
        }
    } else {
        KeyModifiers::default()
    };
    Some(KeyEvent {
        code,
        modifiers,
        raw: sequence.to_string(),
    })
}

fn parse_csi_u_key_sequence(sequence: &str) -> Option<KeyEvent> {
    let body = sequence.strip_prefix("\u{1b}[")?.strip_suffix('u')?;
    let mut parts = body.split(';');
    let keycode = parts.next()?.parse::<u32>().ok()?;
    let modifier = parts
        .next()
        .map(|part| part.parse::<u8>().ok())
        .unwrap_or(Some(1))?;
    if parts.next().is_some() {
        return None;
    }

    keycode_to_key_event(sequence, keycode, modifier)
}

fn parse_modify_other_keys_sequence(sequence: &str) -> Option<KeyEvent> {
    let body = sequence.strip_prefix("\u{1b}[27;")?.strip_suffix('~')?;
    let mut parts = body.split(';');
    let modifier = parts.next()?.parse::<u8>().ok()?;
    let keycode = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    keycode_to_key_event(sequence, keycode, modifier)
}

fn keycode_to_key_event(sequence: &str, keycode: u32, modifier: u8) -> Option<KeyEvent> {
    let code = match keycode {
        9 => KeyCode::Tab,
        13 => KeyCode::Enter,
        27 => KeyCode::Escape,
        127 => KeyCode::Backspace,
        57399..=57408 => KeyCode::Char((b'0' + (keycode - 57399) as u8) as char),
        57409 => KeyCode::Char('.'),
        57410 => KeyCode::Char('/'),
        57411 => KeyCode::Char('*'),
        57412 => KeyCode::Char('-'),
        57413 => KeyCode::Char('+'),
        57414 => KeyCode::Enter,
        57415 => KeyCode::Char('='),
        32..=126 => KeyCode::Char((keycode as u8 as char).to_ascii_lowercase()),
        _ => return None,
    };
    let modifiers = decode_xterm_modifier(modifier);
    Some(KeyEvent {
        code,
        modifiers,
        raw: sequence.to_string(),
    })
}

fn decode_xterm_modifier(modifier: u8) -> KeyModifiers {
    let bits = modifier.saturating_sub(1);
    KeyModifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        ctrl: bits & 4 != 0,
    }
}

/// 文本输入动作。
///
/// 该枚举表达输入框处理按键后的上层语义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInputAction {
    /// 输入内容发生变化。
    Changed,
    /// 提交当前输入。
    Submitted(String),
    /// 请求取消或退出。
    Cancelled,
    /// 按键未改变输入。
    Ignored,
}

/// 文本输入状态。
///
/// 该结构重建旧 `useTextInput` 的核心编辑语义：插入、删除、光标移动、提交和取消。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInputState {
    /// 输入文本。
    pub text: String,
    /// 光标位置，按字符索引计算。
    pub cursor: usize,
    /// 是否允许多行输入。
    pub multiline: bool,
    /// Whether the next non-space printable key should insert a leading space after an image pill.
    pending_space_after_image_ref: bool,
}

/// 文本输入的显示换行模型。
///
/// 旧 `MeasuredText` 会按终端列宽、显示宽度和硬换行计算 wrapped lines。
/// 这里保留 Rust 当前的字符索引体系，同时补齐按 display width 的 visual-line
/// 光标移动基础能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInputLayout {
    /// 所有显示行。
    lines: Vec<WrappedInputLine>,
}

/// 单个显示行。
#[derive(Debug, Clone, PartialEq, Eq)]
struct WrappedInputLine {
    /// 行起始字符索引。
    start: usize,
    /// 行结束字符索引，不包含硬换行字符。
    end: usize,
    /// 该行显示宽度。
    width: usize,
    /// 该行是否从原始文本开头或硬换行之后开始。
    preceded_by_newline: bool,
    /// 该行是否以原始文本中的硬换行结束。
    ends_with_newline: bool,
}

impl TextInputLayout {
    /// 根据文本和列宽构造显示换行模型。
    ///
    /// `columns` 为输入区域宽度；零宽会被当作 1 列处理，避免空布局。
    pub fn new(text: &str, columns: usize) -> Self {
        let columns = columns.max(1);
        let text_len = text.chars().count();
        let mut lines = Vec::new();
        let mut segment_start = 0usize;
        let mut preceded_by_newline = true;

        let chars: Vec<char> = text.chars().collect();
        for index in 0..=text_len {
            let at_end = index == text_len;
            if !at_end && chars.get(index) != Some(&'\n') {
                continue;
            }

            let segment_end = index;
            if segment_start < segment_end {
                wrap_ansi_like_segment(
                    text,
                    segment_start,
                    segment_end,
                    columns,
                    preceded_by_newline,
                    &mut lines,
                );
            } else if at_end {
                if text.is_empty() || text.ends_with('\n') {
                    lines.push(WrappedInputLine {
                        start: segment_start,
                        end: segment_end,
                        width: 0,
                        preceded_by_newline,
                        ends_with_newline: false,
                    });
                }
            } else {
                lines.push(WrappedInputLine {
                    start: segment_start,
                    end: segment_end,
                    width: 0,
                    preceded_by_newline,
                    ends_with_newline: true,
                });
            }

            if !at_end {
                if segment_start < segment_end
                    && let Some(line) = lines.last_mut()
                {
                    line.ends_with_newline = true;
                }
                segment_start = index + 1;
                preceded_by_newline = true;
            } else if lines.is_empty() {
                lines.push(WrappedInputLine {
                    start: 0,
                    end: text_len,
                    width: 0,
                    preceded_by_newline: true,
                    ends_with_newline: false,
                });
            }
        }

        Self { lines }
    }

    /// 返回显示行数量。
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 返回指定光标所在的显示行和显示列。
    pub fn position_from_cursor(&self, text: &str, cursor: usize) -> (usize, usize) {
        let cursor = cursor.min(text.chars().count());
        let line_index = self.line_index_for_cursor(cursor);
        let line = &self.lines[line_index];
        let display_start = line_display_start(text, line);
        let column = if cursor < display_start {
            0
        } else {
            display_width_between(text, display_start, cursor.min(line.end))
        };
        (line_index, column)
    }

    /// 根据显示行和显示列返回字符光标。
    pub fn cursor_from_position(&self, text: &str, line_index: usize, column: usize) -> usize {
        let line = &self.lines[line_index.min(self.lines.len().saturating_sub(1))];
        let display_start = line_display_start(text, line);
        cursor_for_display_column(text, display_start, line.end, column)
    }

    /// 返回当前光标对应的 viewport 起始显示行。
    ///
    /// 旧 `Cursor.getViewportStartLine` 会尽量把光标放在可见窗口中部；当总行数
    /// 不超过 `max_visible_lines` 时从 0 开始显示。
    pub fn viewport_start_line(
        &self,
        text: &str,
        cursor: usize,
        max_visible_lines: Option<usize>,
    ) -> usize {
        let Some(max_visible_lines) = max_visible_lines.filter(|value| *value > 0) else {
            return 0;
        };
        if self.lines.len() <= max_visible_lines {
            return 0;
        }
        let (line, _) = self.position_from_cursor(text, cursor);
        let half = max_visible_lines / 2;
        let mut start = line.saturating_sub(half);
        let end = self.lines.len().min(start + max_visible_lines);
        if end.saturating_sub(start) < max_visible_lines {
            start = end.saturating_sub(max_visible_lines);
        }
        start
    }

    /// 返回 viewport 起始字符 offset。
    pub fn viewport_char_offset(
        &self,
        text: &str,
        cursor: usize,
        max_visible_lines: Option<usize>,
    ) -> usize {
        let start_line = self.viewport_start_line(text, cursor, max_visible_lines);
        self.lines
            .get(start_line)
            .map(|line| line.start)
            .unwrap_or_default()
    }

    /// 返回 viewport 结束字符 offset。
    pub fn viewport_char_end(
        &self,
        text: &str,
        cursor: usize,
        max_visible_lines: Option<usize>,
    ) -> usize {
        let text_len = text.chars().count();
        let Some(max_visible_lines) = max_visible_lines.filter(|value| *value > 0) else {
            return text_len;
        };
        let start_line = self.viewport_start_line(text, cursor, Some(max_visible_lines));
        let end_line = self.lines.len().min(start_line + max_visible_lines);
        if end_line >= self.lines.len() {
            return text_len;
        }
        self.lines
            .get(end_line)
            .map(|line| line.start)
            .unwrap_or(text_len)
    }

    /// 将任意字符 offset 吸附到 grapheme 起始边界。
    pub fn snap_to_grapheme_boundary(text: &str, cursor: usize) -> usize {
        let cursor = cursor.min(text.chars().count());
        let mut previous = 0usize;
        for (offset, _) in grapheme_char_ranges(text) {
            if offset > cursor {
                break;
            }
            previous = offset;
        }
        previous
    }

    /// 查找光标所在显示行。
    fn line_index_for_cursor(&self, cursor: usize) -> usize {
        for (index, line) in self.lines.iter().enumerate() {
            let is_last = index + 1 == self.lines.len();
            if cursor >= line.start
                && (cursor < line.end
                    || (cursor == line.end && (is_last || line.ends_with_newline)))
            {
                return index;
            }
        }
        self.lines.len().saturating_sub(1)
    }
}

impl TextInputState {
    /// 构造空文本输入状态。
    ///
    /// `multiline` 表示是否允许回车插入换行。
    pub fn new(multiline: bool) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            multiline,
            pending_space_after_image_ref: false,
        }
    }

    /// 构造带初始文本的输入状态。
    ///
    /// `text` 是初始文本；`multiline` 表示是否允许多行。
    /// 返回值会把光标放在文本末尾。
    pub fn with_text(text: impl Into<String>, multiline: bool) -> Self {
        let text = normalize_text_nfc(&text.into());
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            multiline,
            pending_space_after_image_ref: false,
        }
    }

    /// 返回按指定列宽换行后的可视行数。
    pub fn visual_line_count(&self, columns: usize) -> usize {
        TextInputLayout::new(&self.text, columns).line_count()
    }

    /// 设置文本并将光标放到文本末尾。
    pub fn set_text(&mut self, text: impl Into<String>) {
        let (text, cursor) = normalize_text_and_cursor(&text.into(), usize::MAX);
        self.text = text;
        self.cursor = cursor;
        self.pending_space_after_image_ref = false;
    }

    /// 设置文本和光标，文本按旧 `MeasuredText` 规则归一化为 NFC。
    pub fn set_text_and_cursor(&mut self, text: impl Into<String>, cursor: usize) {
        let (text, cursor) = normalize_text_and_cursor(&text.into(), cursor);
        self.text = text;
        self.cursor = cursor;
        self.pending_space_after_image_ref = false;
    }

    /// 应用按键事件。
    ///
    /// `event` 是键盘事件；返回值表达输入动作。
    /// 该函数只修改内存状态，不写历史文件、不访问剪贴板。
    pub fn apply_key(&mut self, event: &KeyEvent) -> TextInputAction {
        self.apply_key_with_columns(event, None)
    }

    /// Apply a raw text input chunk using the legacy `useTextInput` default input path.
    ///
    /// This covers terminal chunks that are not represented as a single parsed key:
    /// SSH-coalesced text+Enter (`"o\r"`), unbracketed multiline paste CRs, raw DEL
    /// bytes produced by SSH/tmux backspace, ANSI-decorated text, and the leading
    /// input-mode marker behavior.
    pub fn apply_raw_input_chunk(&mut self, input: &str) -> TextInputAction {
        if input.is_empty() {
            return TextInputAction::Ignored;
        }

        reset_kill_accumulation();
        reset_yank_state();

        if input.contains('\u{7f}') {
            let before = self.clone();
            for _ in input.chars().filter(|ch| *ch == '\u{7f}') {
                self.backspace();
            }
            return if *self == before {
                TextInputAction::Ignored
            } else {
                TextInputAction::Changed
            };
        }

        let text = normalize_legacy_raw_input_text(input);
        if text.is_empty() {
            return TextInputAction::Ignored;
        }

        if self.cursor == 0 && is_input_mode_character(input) {
            self.insert_text_at_cursor(&text);
            self.move_left();
        } else {
            self.insert_text_at_cursor(&text);
        }

        if is_ssh_coalesced_enter(input) {
            TextInputAction::Submitted(self.text.clone())
        } else {
            TextInputAction::Changed
        }
    }

    /// 按指定输入列宽应用按键事件。
    ///
    /// `columns` 存在时，行首/行尾/删除到行首/删除到行尾按旧 `Cursor`
    /// 的 wrapped visual-line 规则处理；缺省时保留当前逻辑行 fallback。
    pub fn apply_key_with_columns(
        &mut self,
        event: &KeyEvent,
        columns: Option<usize>,
    ) -> TextInputAction {
        let is_kill = is_kill_key(event);
        let is_yank = is_yank_key(event);
        if !is_kill {
            reset_kill_accumulation();
        }
        if !is_yank {
            reset_yank_state();
        }

        match &event.code {
            KeyCode::Char(ch) if !event.modifiers.ctrl && !event.modifiers.alt => {
                self.apply_pending_space_after_image_ref(*ch);
                self.insert_char(*ch);
                TextInputAction::Changed
            }
            KeyCode::Char('a') if event.modifiers.ctrl => {
                self.move_to_line_start_for_columns(columns);
                TextInputAction::Changed
            }
            KeyCode::Char('b') if event.modifiers.ctrl => {
                self.move_left();
                TextInputAction::Changed
            }
            KeyCode::Char('e') if event.modifiers.ctrl => {
                self.move_to_line_end_for_columns(columns);
                TextInputAction::Changed
            }
            KeyCode::Char('f') if event.modifiers.ctrl => {
                self.move_right();
                TextInputAction::Changed
            }
            KeyCode::Char('k') if event.modifiers.ctrl => {
                let killed = self.delete_to_line_end_for_columns(columns);
                push_to_kill_ring(killed, KillDirection::Append);
                TextInputAction::Changed
            }
            KeyCode::Char('w') if event.modifiers.ctrl => {
                let killed = self.delete_word_before();
                push_to_kill_ring(killed, KillDirection::Prepend);
                TextInputAction::Changed
            }
            KeyCode::Char('y') if event.modifiers.ctrl => {
                if self.yank() {
                    TextInputAction::Changed
                } else {
                    TextInputAction::Ignored
                }
            }
            KeyCode::Char('y') if event.modifiers.alt => {
                if self.yank_pop() {
                    TextInputAction::Changed
                } else {
                    TextInputAction::Ignored
                }
            }
            KeyCode::Char('d') if event.modifiers.ctrl => {
                if self.text.is_empty() {
                    TextInputAction::Cancelled
                } else {
                    self.delete_forward();
                    TextInputAction::Changed
                }
            }
            KeyCode::Char('u') if event.modifiers.ctrl => {
                let killed = self.delete_to_line_start_for_columns(columns);
                push_to_kill_ring(killed, KillDirection::Prepend);
                TextInputAction::Changed
            }
            KeyCode::Char('d') if event.modifiers.alt => {
                self.delete_word_after();
                TextInputAction::Changed
            }
            KeyCode::Char('b') if event.modifiers.alt => {
                self.move_word_backward();
                TextInputAction::Changed
            }
            KeyCode::Char('f') if event.modifiers.alt => {
                self.move_word_forward();
                TextInputAction::Changed
            }
            KeyCode::Backspace if event.modifiers.ctrl || event.modifiers.alt => {
                let killed = self.delete_word_before();
                push_to_kill_ring(killed, KillDirection::Prepend);
                TextInputAction::Changed
            }
            KeyCode::Delete if event.modifiers.alt => {
                let killed = self.delete_to_line_end_for_columns(columns);
                push_to_kill_ring(killed, KillDirection::Append);
                TextInputAction::Changed
            }
            KeyCode::Left if event.modifiers.ctrl || event.modifiers.alt => {
                self.move_word_backward();
                TextInputAction::Changed
            }
            KeyCode::Right if event.modifiers.ctrl || event.modifiers.alt => {
                self.move_word_forward();
                TextInputAction::Changed
            }
            KeyCode::Left => {
                self.move_left();
                TextInputAction::Changed
            }
            KeyCode::Right => {
                self.move_right();
                TextInputAction::Changed
            }
            KeyCode::Home => {
                self.move_to_line_start_for_columns(columns);
                TextInputAction::Changed
            }
            KeyCode::End => {
                self.move_to_line_end_for_columns(columns);
                TextInputAction::Changed
            }
            KeyCode::Backspace => {
                self.backspace();
                TextInputAction::Changed
            }
            KeyCode::Delete => {
                self.delete_forward();
                TextInputAction::Changed
            }
            KeyCode::Enter if self.multiline && self.remove_trailing_backslash_before_cursor() => {
                self.pending_space_after_image_ref = false;
                self.insert_char('\n');
                TextInputAction::Changed
            }
            KeyCode::Enter if event.modifiers.shift || event.modifiers.alt => {
                self.pending_space_after_image_ref = false;
                self.insert_char('\n');
                TextInputAction::Changed
            }
            KeyCode::Enter => TextInputAction::Submitted(self.text.clone()),
            KeyCode::Escape => TextInputAction::Cancelled,
            _ => TextInputAction::Ignored,
        }
    }

    /// Insert a legacy image placeholder and arm the lazy separator used by PromptInput.
    ///
    /// TS `onImagePaste()` inserts a space before a second consecutive image pill if the
    /// previous pill was still armed, then the next non-space printable key inserts one
    /// leading space before the typed character.
    pub fn insert_image_ref_like_legacy_ts(&mut self, paste_id: i64) {
        let prefix = if self.pending_space_after_image_ref {
            " "
        } else {
            ""
        };
        self.insert_text_at_cursor(&format!("{prefix}[Image #{paste_id}]"));
        self.pending_space_after_image_ref = true;
    }

    /// 渲染输入行为 UI 节点。
    ///
    /// `placeholder` 是空输入时的占位文本；返回值包含提示符和当前文本。
    /// 该函数不绘制真实光标，只用 `|` 表示离屏快照光标。
    pub fn render(&self, placeholder: &str) -> UiNode {
        let display = if self.text.is_empty() {
            UiNode::styled_text(placeholder, TextStyle::dim())
        } else {
            render_text_input_content(&self.text, self.cursor)
        };
        UiNode::row(vec![
            UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion)),
            display,
        ])
    }

    /// 按旧 `Cursor.render(...)` 语义渲染带包裹、viewport、mask 和 ghost 的输入内容。
    ///
    /// 该方法保留 `render` 的 prompt 包装，但文本区域会使用 `TextInputLayout`
    /// 的显示行模型：`max_visible_lines` 会裁剪到当前光标附近，`mask` 会遮蔽
    /// 非末行并只保留末行最后 6 个 grapheme，`ghost_text` 仅在光标位于输入末尾
    /// 时显示。
    pub fn render_with_columns(
        &self,
        placeholder: &str,
        columns: usize,
        cursor_char: &str,
        mask: Option<&str>,
        ghost_text: Option<&str>,
        max_visible_lines: Option<usize>,
    ) -> UiNode {
        let display = if self.text.is_empty() {
            UiNode::styled_text(placeholder, TextStyle::dim())
        } else {
            render_text_input_content_with_layout(
                &self.text,
                self.cursor,
                columns,
                cursor_char,
                mask.unwrap_or_default(),
                ghost_text,
                max_visible_lines,
            )
        };
        render_prompt_prefixed_input(display)
    }

    /// 将光标从图片引用内部吸附到最近边界。
    pub fn snap_cursor_out_of_image_ref(&mut self) {
        self.cursor = snap_cursor_out_of_image_ref(&self.text, self.cursor);
    }

    /// 插入字符。
    ///
    /// `ch` 是待插入字符；函数会把光标后移一位。
    fn insert_char(&mut self, ch: char) {
        let byte_index = char_to_byte_index(&self.text, self.cursor);
        self.text.insert(byte_index, ch);
        self.normalize_preserving_raw_cursor(self.cursor + 1);
    }

    /// 左移光标。
    ///
    /// 光标已在开头时保持不变。
    fn move_left(&mut self) {
        if let Some((start, _end)) = image_ref_ending_at(&self.text, self.cursor) {
            self.cursor = start;
            return;
        }
        self.cursor = prev_grapheme_cursor(&self.text, self.cursor);
    }

    /// 右移光标。
    ///
    /// 光标已在末尾时保持不变。
    fn move_right(&mut self) {
        if let Some((_start, end)) = image_ref_starting_at(&self.text, self.cursor) {
            self.cursor = end;
            return;
        }
        self.cursor = next_grapheme_cursor(&self.text, self.cursor);
    }

    /// 移动到当前逻辑行开头。
    fn move_to_line_start(&mut self) {
        let chars: Vec<char> = self.text.chars().collect();
        self.cursor = line_start_before(&chars, self.cursor.min(chars.len()));
    }

    /// 移动到当前逻辑行结尾。
    fn move_to_line_end(&mut self) {
        let chars: Vec<char> = self.text.chars().collect();
        self.cursor = line_end_after(&chars, self.cursor.min(chars.len()));
    }

    /// 按列宽移动到当前显示行开头。
    fn move_to_line_start_for_columns(&mut self, columns: Option<usize>) {
        let Some(columns) = columns else {
            self.move_to_line_start();
            return;
        };
        let layout = TextInputLayout::new(&self.text, columns);
        let (line, column) = layout.position_from_cursor(&self.text, self.cursor);
        let target_line = if column == 0 && line > 0 {
            line - 1
        } else {
            line
        };
        self.cursor = layout.cursor_from_position(&self.text, target_line, 0);
    }

    /// 按列宽移动到当前显示行结尾。
    fn move_to_line_end_for_columns(&mut self, columns: Option<usize>) {
        let Some(columns) = columns else {
            self.move_to_line_end();
            return;
        };
        let layout = TextInputLayout::new(&self.text, columns);
        let (line, _) = layout.position_from_cursor(&self.text, self.cursor);
        let Some(wrapped_line) = layout.lines.get(line) else {
            return;
        };
        self.cursor = layout.cursor_from_position(&self.text, line, wrapped_line.width);
    }

    /// 移动到前一个 word 开头。
    fn move_word_backward(&mut self) {
        self.cursor =
            snap_out_of_image_ref(&self.text, prev_word_start(&self.text, self.cursor), true);
    }

    /// 移动到下一个 word 开头。
    fn move_word_forward(&mut self) {
        self.cursor =
            snap_out_of_image_ref(&self.text, next_word_start(&self.text, self.cursor), false);
    }

    /// 上移到上一逻辑行。
    ///
    /// 返回值表示光标是否发生移动；多行输入的方向键会先尝试该逻辑，再回退到历史导航。
    pub fn move_up_logical_line(&mut self) -> bool {
        let chars: Vec<char> = self.text.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let current_start = line_start_before(&chars, cursor);
        if current_start == 0 {
            return false;
        }

        let previous_end = current_start.saturating_sub(1);
        let previous_start = line_start_before(&chars, previous_end);
        let column = cursor.saturating_sub(current_start);
        self.cursor = min(previous_start + column, previous_end);
        true
    }

    /// 按显示换行上移一行。
    ///
    /// `columns` 是输入区域列宽；当光标已在第一条显示行时返回 false，
    /// 由上层回退到历史导航。
    pub fn move_up_visual_line(&mut self, columns: usize) -> bool {
        let layout = TextInputLayout::new(&self.text, columns);
        let (line, column) = layout.position_from_cursor(&self.text, self.cursor);
        if line == 0 {
            return false;
        }
        self.cursor = layout.cursor_from_position(&self.text, line - 1, column);
        true
    }

    /// 下移到下一逻辑行。
    ///
    /// 返回值表示光标是否发生移动；多行输入的方向键会先尝试该逻辑，再回退到历史导航。
    pub fn move_down_logical_line(&mut self) -> bool {
        let chars: Vec<char> = self.text.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let current_end = line_end_after(&chars, cursor);
        if current_end >= chars.len() {
            return false;
        }

        let next_start = current_end + 1;
        let next_end = line_end_after(&chars, next_start);
        let current_start = line_start_before(&chars, cursor);
        let column = cursor.saturating_sub(current_start);
        self.cursor = min(next_start + column, next_end);
        true
    }

    /// 按显示换行下移一行。
    ///
    /// `columns` 是输入区域列宽；当光标已在最后一条显示行时返回 false，
    /// 由上层回退到历史导航。
    pub fn move_down_visual_line(&mut self, columns: usize) -> bool {
        let layout = TextInputLayout::new(&self.text, columns);
        let (line, column) = layout.position_from_cursor(&self.text, self.cursor);
        if line + 1 >= layout.line_count() {
            return false;
        }
        self.cursor = layout.cursor_from_position(&self.text, line + 1, column);
        true
    }

    /// 按旧 PromptInput 点击坐标定位光标。
    ///
    /// `local_row` / `local_column` 是相对输入文本区域左上角的坐标；
    /// `max_visible_lines` 存在时会先按当前光标计算 viewport 起始显示行，
    /// 再把点击行映射回完整 wrapped-line 模型。
    pub fn set_cursor_from_visual_position(
        &mut self,
        columns: usize,
        local_row: usize,
        local_column: usize,
        max_visible_lines: Option<usize>,
    ) {
        if self.text.is_empty() {
            self.cursor = 0;
            return;
        }

        let layout = TextInputLayout::new(&self.text, columns);
        let viewport_start = layout.viewport_start_line(&self.text, self.cursor, max_visible_lines);
        let target_line = viewport_start.saturating_add(local_row);
        self.cursor = layout.cursor_from_position(&self.text, target_line, local_column);
        self.snap_cursor_out_of_image_ref();
    }

    /// 删除光标前字符。
    ///
    /// 光标在开头时不修改文本。
    fn backspace(&mut self) {
        if let Some((_start, end)) = image_ref_starting_at(&self.text, self.cursor) {
            let chars_len = self.text.chars().count();
            let delete_end = if end < chars_len && char_at(&self.text, end) == Some(' ') {
                end + 1
            } else {
                end
            };
            self.replace_char_range(self.cursor, delete_end, "");
            return;
        }

        if let Some((start, end)) = image_ref_ending_at(&self.text, self.cursor) {
            self.replace_char_range(start, end, "");
            self.cursor = start;
            return;
        }

        if self.cursor == 0 {
            return;
        }
        let previous = prev_grapheme_cursor(&self.text, self.cursor);
        let start = char_to_byte_index(&self.text, previous);
        let end = char_to_byte_index(&self.text, self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor = previous;
    }

    /// 删除光标后字符。
    ///
    /// 光标在末尾时不修改文本。
    fn delete_forward(&mut self) {
        if let Some((_start, end)) = image_ref_starting_at(&self.text, self.cursor) {
            self.replace_char_range(self.cursor, end, "");
            return;
        }

        if self.cursor >= self.text.chars().count() {
            return;
        }
        let next = next_grapheme_cursor(&self.text, self.cursor);
        let start = char_to_byte_index(&self.text, self.cursor);
        let end = char_to_byte_index(&self.text, next);
        self.text.replace_range(start..end, "");
    }

    /// 删除到当前逻辑行开头。
    fn delete_to_line_start(&mut self) -> String {
        if self.cursor == 0 {
            return String::new();
        }

        let chars: Vec<char> = self.text.chars().collect();
        if chars.get(self.cursor.saturating_sub(1)) == Some(&'\n') {
            let killed = "\n".to_string();
            self.replace_char_range(self.cursor - 1, self.cursor, "");
            self.cursor -= 1;
            return killed;
        }

        let start = line_start_before(&chars, self.cursor);
        let killed = chars[start..self.cursor].iter().collect();
        self.replace_char_range(start, self.cursor, "");
        self.cursor = start;
        killed
    }

    /// 删除到当前显示行开头。
    fn delete_to_line_start_for_columns(&mut self, columns: Option<usize>) -> String {
        let Some(columns) = columns else {
            return self.delete_to_line_start();
        };
        if self.cursor == 0 {
            return String::new();
        }
        let chars: Vec<char> = self.text.chars().collect();
        if chars.get(self.cursor.saturating_sub(1)) == Some(&'\n') {
            let killed = "\n".to_string();
            self.replace_char_range(self.cursor - 1, self.cursor, "");
            self.cursor -= 1;
            return killed;
        }

        let layout = TextInputLayout::new(&self.text, columns);
        let (line, column) = layout.position_from_cursor(&self.text, self.cursor);
        let target_line = if column == 0 && line > 0 {
            line - 1
        } else {
            line
        };
        let start = layout.cursor_from_position(&self.text, target_line, 0);
        let killed = chars[start..self.cursor].iter().collect();
        self.replace_char_range(start, self.cursor, "");
        self.cursor = start;
        killed
    }

    /// 删除到当前逻辑行结尾。
    fn delete_to_line_end(&mut self) -> String {
        let chars: Vec<char> = self.text.chars().collect();
        if self.cursor >= chars.len() {
            return String::new();
        }

        if chars.get(self.cursor) == Some(&'\n') {
            let killed = "\n".to_string();
            self.replace_char_range(self.cursor, self.cursor + 1, "");
            return killed;
        }

        let end = line_end_after(&chars, self.cursor);
        let killed = chars[self.cursor..end].iter().collect();
        self.replace_char_range(self.cursor, end, "");
        killed
    }

    /// 删除到当前显示行结尾。
    fn delete_to_line_end_for_columns(&mut self, columns: Option<usize>) -> String {
        let Some(columns) = columns else {
            return self.delete_to_line_end();
        };
        let chars: Vec<char> = self.text.chars().collect();
        if self.cursor >= chars.len() {
            return String::new();
        }
        if chars.get(self.cursor) == Some(&'\n') {
            let killed = "\n".to_string();
            self.replace_char_range(self.cursor, self.cursor + 1, "");
            return killed;
        }

        let layout = TextInputLayout::new(&self.text, columns);
        let (line, _) = layout.position_from_cursor(&self.text, self.cursor);
        let Some(wrapped_line) = layout.lines.get(line) else {
            return String::new();
        };
        let end = layout.cursor_from_position(&self.text, line, wrapped_line.width);
        let killed = chars[self.cursor..end].iter().collect();
        self.replace_char_range(self.cursor, end, "");
        killed
    }

    /// 删除光标前一个 word，并避免留下半个图片引用。
    fn delete_word_before(&mut self) -> String {
        if self.cursor == 0 {
            return String::new();
        }

        let chars: Vec<char> = self.text.chars().collect();
        let target =
            snap_out_of_image_ref(&self.text, prev_word_start(&self.text, self.cursor), true);
        let killed = chars[target..self.cursor].iter().collect();
        self.replace_char_range(target, self.cursor, "");
        self.cursor = target;
        killed
    }

    /// 删除光标后一个 word，并避免留下半个图片引用。
    fn delete_word_after(&mut self) {
        let chars_len = self.text.chars().count();
        if self.cursor >= chars_len {
            return;
        }

        let target =
            snap_out_of_image_ref(&self.text, next_word_end(&self.text, self.cursor), false);
        self.replace_char_range(self.cursor, target, "");
    }

    /// 粘贴最近一次 kill ring 内容。
    fn yank(&mut self) -> bool {
        let text = get_last_kill();
        if text.is_empty() {
            return false;
        }
        let start = self.cursor;
        self.insert_text_at_cursor(&text);
        record_yank(start, self.cursor.saturating_sub(start));
        true
    }

    /// 轮换刚刚 yank 出来的 kill ring 内容。
    fn yank_pop(&mut self) -> bool {
        let Some((text, start, len)) = yank_pop() else {
            return false;
        };
        let end = start.saturating_add(len).min(self.text.chars().count());
        self.replace_char_range(start, end, &text);
        update_yank_len(self.cursor.saturating_sub(start));
        true
    }

    /// 按字符索引替换文本范围。
    fn replace_char_range(&mut self, start: usize, end: usize, replacement: &str) {
        let byte_start = char_to_byte_index(&self.text, start);
        let byte_end = char_to_byte_index(&self.text, end);
        let raw_cursor = start + replacement.chars().count();
        self.text.replace_range(byte_start..byte_end, replacement);
        self.normalize_preserving_raw_cursor(raw_cursor);
    }

    /// 在光标处插入文本。
    fn insert_text_at_cursor(&mut self, text: &str) {
        let byte_index = char_to_byte_index(&self.text, self.cursor);
        let target_cursor = self.cursor + text.chars().count();
        self.text.insert_str(byte_index, text);
        self.normalize_preserving_raw_cursor(target_cursor);
    }

    fn apply_pending_space_after_image_ref(&mut self, ch: char) {
        if !self.pending_space_after_image_ref {
            return;
        }
        self.pending_space_after_image_ref = false;
        if !ch.is_whitespace() && !ch.is_control() {
            self.insert_text_at_cursor(" ");
        }
    }

    /// 删除光标前的反斜杠。
    fn remove_trailing_backslash_before_cursor(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let chars: Vec<char> = self.text.chars().collect();
        if chars.get(self.cursor - 1) != Some(&'\\') {
            return false;
        }
        let start = char_to_byte_index(&self.text, self.cursor - 1);
        let end = char_to_byte_index(&self.text, self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
        true
    }

    /// 将当前文本归一化为 NFC，并按归一化后的原始前缀长度重算光标。
    fn normalize_preserving_raw_cursor(&mut self, raw_cursor: usize) {
        let (text, cursor) = normalize_text_and_cursor(&self.text, raw_cursor);
        self.text = text;
        self.cursor = cursor;
    }
}

/// 选择列表状态。
///
/// 该结构重建旧 `Select` 组件的键盘移动和确认语义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectState {
    /// 选项集合。
    pub options: Vec<SelectOption>,
    /// 当前选中项。
    pub selected_index: usize,
}

impl SelectState {
    /// 构造选择列表状态。
    ///
    /// `options` 是选项集合；返回值默认选中第一项。
    /// 当选项为空时返回 `TuiError::InvalidInput`。
    pub fn new(options: Vec<SelectOption>) -> Result<Self, TuiError> {
        if options.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.selectStateRequiresOption"),
            });
        }
        Ok(Self {
            options,
            selected_index: 0,
        })
    }

    /// 应用选择列表按键。
    ///
    /// `event` 是键盘事件；返回值在确认时包含选中值。
    /// 该函数只修改内存状态。
    pub fn apply_key(&mut self, event: &KeyEvent) -> Option<String> {
        match event.code {
            KeyCode::Up => {
                self.selected_index = self.selected_index.saturating_sub(1);
                None
            }
            KeyCode::Down => {
                self.selected_index = min(self.selected_index + 1, self.options.len() - 1);
                None
            }
            KeyCode::Home => {
                self.selected_index = 0;
                None
            }
            KeyCode::End => {
                self.selected_index = self.options.len() - 1;
                None
            }
            KeyCode::Enter => Some(self.options[self.selected_index].value.clone()),
            _ => None,
        }
    }

    /// 渲染选择列表。
    ///
    /// 返回值复用 `select` 组件生成 UI 节点。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        select(&self.options, self.selected_index)
    }
}

/// 虚拟列表窗口。
///
/// 该结构表达长列表的滚动窗口，用于迁移旧 `VirtualMessageList` 的离屏基础行为。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualListState<T> {
    /// 完整项目集合。
    pub items: Vec<T>,
    /// 顶部可见项目索引。
    pub offset: usize,
    /// 可见行数。
    pub visible_rows: usize,
}

impl<T> VirtualListState<T> {
    /// 构造虚拟列表。
    ///
    /// `items` 是完整项目；`visible_rows` 是可见行数。
    /// 当可见行数为零时返回 `TuiError::InvalidInput`。
    pub fn new(items: Vec<T>, visible_rows: usize) -> Result<Self, TuiError> {
        if visible_rows == 0 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.virtualListVisibleRowsMustBePositive"),
            });
        }
        Ok(Self {
            items,
            offset: 0,
            visible_rows,
        })
    }

    /// 向上滚动一行。
    ///
    /// 返回值表示滚动后的顶部索引。
    pub fn scroll_up(&mut self) -> usize {
        self.offset = self.offset.saturating_sub(1);
        self.offset
    }

    /// 向下滚动一行。
    ///
    /// 返回值表示滚动后的顶部索引。
    pub fn scroll_down(&mut self) -> usize {
        let max_offset = self.items.len().saturating_sub(self.visible_rows);
        self.offset = min(self.offset + 1, max_offset);
        self.offset
    }

    /// 滚动到指定索引。
    ///
    /// `index` 是希望置顶的项目索引；返回值是裁剪后的顶部索引。
    pub fn scroll_to(&mut self, index: usize) -> usize {
        let max_offset = self.items.len().saturating_sub(self.visible_rows);
        self.offset = min(index, max_offset);
        self.offset
    }

    /// 返回当前可见项目切片。
    ///
    /// 返回值不会复制项目内容。
    pub fn visible_items(&self) -> &[T] {
        let end = min(self.offset + self.visible_rows, self.items.len());
        &self.items[self.offset..end]
    }
}

/// REPL 消息行。
///
/// 该结构保存 Rust REPL 运行态快照需要的消息内容。
fn char_to_byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn normalize_legacy_raw_input_text(input: &str) -> String {
    let stripped = strip_ansi_like_sequences(input);
    let mut chars: Vec<char> = stripped.chars().collect();
    if chars.last() == Some(&'\r')
        && chars.len() >= 2
        && chars[..chars.len() - 1]
            .iter()
            .all(|ch| *ch != '\r' && *ch != '\n')
        && chars[chars.len() - 2] != '\\'
    {
        chars.pop();
    }
    chars
        .into_iter()
        .map(|ch| if ch == '\r' { '\n' } else { ch })
        .collect()
}

fn is_ssh_coalesced_enter(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    chars.len() > 1
        && chars.last() == Some(&'\r')
        && chars[..chars.len() - 1].iter().all(|ch| *ch != '\r')
        && chars[chars.len() - 2] != '\\'
}

fn is_input_mode_character(input: &str) -> bool {
    input == "!"
}

fn strip_ansi_like_sequences(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        if let Some(end) = ansi_escape_sequence_end_at(text, index) {
            index = end;
            continue;
        }
        output.push(chars[index]);
        index += 1;
    }
    output
}

fn normalize_text_nfc(text: &str) -> String {
    text.nfc().collect()
}

fn normalize_text_and_cursor(text: &str, cursor: usize) -> (String, usize) {
    let cursor = cursor.min(text.chars().count());
    let prefix: String = text.chars().take(cursor).collect();
    let normalized_cursor = normalize_text_nfc(&prefix).chars().count();
    let normalized = normalize_text_nfc(text);
    (normalized, normalized_cursor)
}

fn char_at(text: &str, char_index: usize) -> Option<char> {
    text.chars().nth(char_index)
}

fn image_ref_ending_at(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let before: String = text.chars().take(cursor).collect();
    let start = before.rfind("[Image #")?;
    let suffix = &before[start..];
    if is_image_ref(suffix) {
        Some((start, cursor))
    } else {
        None
    }
}

fn image_ref_starting_at(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let after: String = text.chars().skip(cursor).collect();
    if !after.starts_with("[Image #") {
        return None;
    }
    let end = after.find(']')? + 1;
    let candidate = &after[..end];
    if is_image_ref(candidate) {
        Some((cursor, cursor + candidate.chars().count()))
    } else {
        None
    }
}

fn is_image_ref(candidate: &str) -> bool {
    let Some(inner) = candidate
        .strip_prefix("[Image #")
        .and_then(|value| value.strip_suffix(']'))
    else {
        return false;
    };
    !inner.is_empty() && inner.chars().all(|ch| ch.is_ascii_digit())
}

fn snap_out_of_image_ref(text: &str, cursor: usize, toward_start: bool) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index..].starts_with(&['[', 'I', 'm', 'a', 'g', 'e', ' ', '#']) {
            let Some(relative_end) = chars[index..].iter().position(|ch| *ch == ']') else {
                index += 1;
                continue;
            };
            let end = index + relative_end + 1;
            let candidate: String = chars[index..end].iter().collect();
            if is_image_ref(&candidate) && cursor > index && cursor < end {
                return if toward_start { index } else { end };
            }
            index = end;
        } else {
            index += 1;
        }
    }
    cursor
}

fn snap_cursor_out_of_image_ref(text: &str, cursor: usize) -> usize {
    let Some((start, end)) = image_ref_containing(text, cursor) else {
        return cursor;
    };
    let mid = (start + end) as f64 / 2.0;
    if (cursor as f64) < mid { start } else { end }
}

fn image_ref_containing(text: &str, cursor: usize) -> Option<(usize, usize)> {
    image_ref_ranges(text)
        .into_iter()
        .find(|(start, end)| cursor > *start && cursor < *end)
}

fn image_ref_ranges(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut ranges = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        if chars[index..].starts_with(&['[', 'I', 'm', 'a', 'g', 'e', ' ', '#']) {
            let Some(relative_end) = chars[index..].iter().position(|ch| *ch == ']') else {
                index += 1;
                continue;
            };
            let end = index + relative_end + 1;
            let candidate: String = chars[index..end].iter().collect();
            if is_image_ref(&candidate) {
                ranges.push((index, end));
                index = end;
                continue;
            }
        }
        index += 1;
    }

    ranges
}

fn prev_word_start(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.chars().count());
    let mut previous = None;
    for range in word_like_ranges(text) {
        if range.start < cursor && cursor <= range.end {
            return range.start;
        }
        if range.start < cursor {
            previous = Some(range.start);
        }
    }
    previous.unwrap_or(0)
}

fn next_word_start(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.chars().count());
    for range in word_like_ranges(text) {
        if range.start > cursor {
            return range.start;
        }
    }
    text.chars().count()
}

fn next_word_end(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.chars().count());
    for range in word_like_ranges(text) {
        if cursor < range.start {
            return range.end;
        }
        if range.start <= cursor && cursor < range.end {
            return range.end;
        }
    }
    text.chars().count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WordRange {
    start: usize,
    end: usize,
}

fn word_like_ranges(text: &str) -> Vec<WordRange> {
    let mut ranges = Vec::new();
    for (byte_start, word) in text.unicode_word_indices() {
        let char_start = text[..byte_start].chars().count();
        if word.chars().all(is_cjk_word_char) {
            for (offset, _) in word.chars().enumerate() {
                ranges.push(WordRange {
                    start: char_start + offset,
                    end: char_start + offset + 1,
                });
            }
        } else {
            ranges.push(WordRange {
                start: char_start,
                end: char_start + word.chars().count(),
            });
        }
    }
    ranges
}

fn is_cjk_word_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xf900..=0xfaff
            | 0x3040..=0x309f
            | 0x30a0..=0x30ff
            | 0xac00..=0xd7af
    )
}

fn line_start_before(chars: &[char], cursor: usize) -> usize {
    chars[..cursor]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map(|index| index + 1)
        .unwrap_or(0)
}

fn line_end_after(chars: &[char], cursor: usize) -> usize {
    chars[cursor..]
        .iter()
        .position(|ch| *ch == '\n')
        .map(|index| cursor + index)
        .unwrap_or(chars.len())
}

fn wrap_ansi_like_segment(
    text: &str,
    segment_start: usize,
    segment_end: usize,
    columns: usize,
    first_preceded_by_newline: bool,
    lines: &mut Vec<WrappedInputLine>,
) {
    let words = split_segment_on_spaces(text, segment_start, segment_end);
    let mut row_start = segment_start;
    let mut row_end = segment_start;
    let mut row_width = 0usize;
    let mut preceded_by_newline = first_preceded_by_newline;

    for (index, word) in words.iter().enumerate() {
        if index != 0 {
            if row_width >= columns {
                push_wrapped_input_line(lines, row_start, row_end, preceded_by_newline, text);
                row_start = row_end;
                row_width = 0;
                preceded_by_newline = false;
            }

            row_end += 1;
            row_width += 1;
        }

        let word_width = display_width_between(text, word.start, word.end);
        if word_width > columns {
            let remaining_columns = columns.saturating_sub(row_width);
            let breaks_starting_this_line =
                1 + word_width.saturating_sub(remaining_columns + 1) / columns;
            let breaks_starting_next_line = word_width.saturating_sub(1) / columns;
            if breaks_starting_next_line < breaks_starting_this_line {
                push_wrapped_input_line(lines, row_start, row_end, preceded_by_newline, text);
                row_start = row_end;
                row_width = 0;
                preceded_by_newline = false;
            }

            wrap_long_word_into_lines(
                text,
                word.start,
                word.end,
                columns,
                &mut row_start,
                &mut row_end,
                &mut row_width,
                &mut preceded_by_newline,
                lines,
            );
            continue;
        }

        if row_width + word_width > columns && row_width > 0 && word_width > 0 {
            push_wrapped_input_line(lines, row_start, row_end, preceded_by_newline, text);
            row_start = row_end;
            row_width = 0;
            preceded_by_newline = false;
        }

        row_end = word.end;
        row_width += word_width;
    }

    push_wrapped_input_line(lines, row_start, segment_end, preceded_by_newline, text);
}

#[derive(Debug, Clone, Copy)]
struct SegmentWord {
    start: usize,
    end: usize,
}

fn split_segment_on_spaces(text: &str, start: usize, end: usize) -> Vec<SegmentWord> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut word_start = start;
    let mut index = start;
    while index < end {
        if let Some(sequence_end) = ansi_escape_sequence_end_at(text, index) {
            index = sequence_end.min(end);
            continue;
        }
        if chars.get(index) == Some(&' ') {
            words.push(SegmentWord {
                start: word_start,
                end: index,
            });
            word_start = index + 1;
        }
        index += 1;
    }
    words.push(SegmentWord {
        start: word_start,
        end,
    });
    words
}

#[allow(clippy::too_many_arguments)]
fn wrap_long_word_into_lines(
    text: &str,
    word_start: usize,
    word_end: usize,
    columns: usize,
    row_start: &mut usize,
    row_end: &mut usize,
    row_width: &mut usize,
    preceded_by_newline: &mut bool,
    lines: &mut Vec<WrappedInputLine>,
) {
    let grapheme_ranges = grapheme_char_ranges(text);
    let mut index = word_start;
    while index < word_end {
        if let Some(sequence_end) = ansi_escape_sequence_end_at(text, index) {
            *row_end = sequence_end.min(word_end);
            index = *row_end;
            continue;
        }

        let Some((offset, grapheme)) = grapheme_ranges
            .iter()
            .copied()
            .find(|(offset, _)| *offset == index)
        else {
            break;
        };
        let grapheme_end = offset + grapheme.chars().count();
        if grapheme_end > word_end {
            break;
        }

        let grapheme_width = display_width_grapheme(grapheme);
        if *row_width + grapheme_width <= columns || *row_width == 0 {
            *row_end = grapheme_end;
            *row_width += grapheme_width;
            index = grapheme_end;
        } else {
            push_wrapped_input_line(lines, *row_start, *row_end, *preceded_by_newline, text);
            *row_start = *row_end;
            *row_width = 0;
            *preceded_by_newline = false;
        }

        if *row_width == columns && index < word_end {
            push_wrapped_input_line(lines, *row_start, *row_end, *preceded_by_newline, text);
            *row_start = *row_end;
            *row_width = 0;
            *preceded_by_newline = false;
        }
    }
}

fn push_wrapped_input_line(
    lines: &mut Vec<WrappedInputLine>,
    start: usize,
    end: usize,
    preceded_by_newline: bool,
    text: &str,
) {
    lines.push(WrappedInputLine {
        start,
        end,
        width: display_width_between(text, start, end),
        preceded_by_newline,
        ends_with_newline: false,
    });
}

fn display_width_between(text: &str, start: usize, end: usize) -> usize {
    crate::text_width::display_width_between(text, start, end)
}

fn display_width_grapheme(grapheme: &str) -> usize {
    let mut chars = grapheme.chars();
    let Some(first) = chars.next() else {
        return 0;
    };
    let first_cp = first as u32;

    if (0x1f1e6..=0x1f1ff).contains(&first_cp) {
        let count = 1 + chars.count();
        return if count == 1 { 1 } else { 2 };
    }

    if grapheme.chars().count() == 2 {
        let mut chars = grapheme.chars();
        let first = chars.next().unwrap_or_default() as u32;
        let second = chars.next().unwrap_or_default() as u32;
        if second == 0xfe0f && ((0x30..=0x39).contains(&first) || first == 0x23 || first == 0x2a) {
            return 1;
        }
    }

    let non_zero_width_chars: Vec<char> = grapheme
        .chars()
        .filter(|ch| !is_zero_width_codepoint(*ch as u32))
        .collect();
    if non_zero_width_chars.is_empty() {
        return 0;
    }
    if non_zero_width_chars.len() == 1 {
        return UnicodeWidthChar::width(non_zero_width_chars[0]).unwrap_or(0);
    }

    UnicodeWidthStr::width(grapheme)
}

fn is_zero_width_codepoint(codepoint: u32) -> bool {
    if (0x20..0x7f).contains(&codepoint) {
        return false;
    }
    if (0xa0..0x0300).contains(&codepoint) {
        return codepoint == 0x00ad;
    }

    if codepoint <= 0x1f || (0x7f..=0x9f).contains(&codepoint) {
        return true;
    }

    if (0x200b..=0x200d).contains(&codepoint)
        || codepoint == 0xfeff
        || (0x2060..=0x2064).contains(&codepoint)
    {
        return true;
    }

    if (0xfe00..=0xfe0f).contains(&codepoint) || (0xe0100..=0xe01ef).contains(&codepoint) {
        return true;
    }

    if (0x0300..=0x036f).contains(&codepoint)
        || (0x1ab0..=0x1aff).contains(&codepoint)
        || (0x1dc0..=0x1dff).contains(&codepoint)
        || (0x20d0..=0x20ff).contains(&codepoint)
        || (0xfe20..=0xfe2f).contains(&codepoint)
    {
        return true;
    }

    if (0x0900..=0x0d4f).contains(&codepoint) {
        let offset = codepoint & 0x7f;
        if offset <= 0x03
            || (0x3a..=0x4f).contains(&offset)
            || (0x51..=0x57).contains(&offset)
            || (0x62..=0x63).contains(&offset)
        {
            return true;
        }
    }

    if codepoint == 0x0e31
        || (0x0e34..=0x0e3a).contains(&codepoint)
        || (0x0e47..=0x0e4e).contains(&codepoint)
        || codepoint == 0x0eb1
        || (0x0eb4..=0x0ebc).contains(&codepoint)
        || (0x0ec8..=0x0ecd).contains(&codepoint)
    {
        return true;
    }

    if (0x0600..=0x0605).contains(&codepoint)
        || codepoint == 0x06dd
        || codepoint == 0x070f
        || codepoint == 0x08e2
    {
        return true;
    }

    (0xd800..=0xdfff).contains(&codepoint) || (0xe0000..=0xe007f).contains(&codepoint)
}

fn line_display_start(text: &str, line: &WrappedInputLine) -> usize {
    if line.preceded_by_newline {
        return line.start;
    }
    let mut display_start = line.start;
    for (offset, grapheme) in grapheme_char_ranges(text) {
        let grapheme_end = offset + grapheme.chars().count();
        if offset < line.start || grapheme_end > line.end {
            continue;
        }
        if grapheme.chars().all(char::is_whitespace) {
            display_start = grapheme_end;
        } else {
            break;
        }
    }
    display_start
}

fn cursor_for_display_column(text: &str, start: usize, end: usize, target_column: usize) -> usize {
    let mut width = 0usize;
    let mut index = start.min(text.chars().count());
    while index < end {
        if let Some(sequence_end) = ansi_escape_sequence_end_at(text, index) {
            index = sequence_end.min(end);
            continue;
        }
        let Some((offset, grapheme)) = grapheme_char_ranges(text)
            .into_iter()
            .find(|(offset, _)| *offset == index)
        else {
            break;
        };
        let grapheme_end = offset + grapheme.chars().count();
        if grapheme_end > end {
            break;
        }
        let grapheme_width = display_width_grapheme(grapheme);
        if width + grapheme_width > target_column {
            return offset;
        }
        width += grapheme_width;
        index = grapheme_end;
    }
    end
}

fn ansi_escape_sequence_end_at(text: &str, cursor: usize) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    let first = *chars.get(cursor)?;
    if first == '\u{9b}' {
        return control_sequence_end(&chars, cursor + 1);
    }
    if first == '\u{9d}' {
        return string_sequence_end(&chars, cursor + 1);
    }
    if matches!(first, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}') {
        return string_sequence_end(&chars, cursor + 1);
    }

    if first != '\x1b' {
        return None;
    }
    let second = *chars.get(cursor + 1)?;
    match second {
        '[' => control_sequence_end(&chars, cursor + 2),
        ']' => string_sequence_end(&chars, cursor + 2),
        'P' | 'X' | '^' | '_' => string_sequence_end(&chars, cursor + 2),
        '(' | ')' | '*' | '+' | '-' | '.' | '/' => Some((cursor + 3).min(chars.len())),
        '@'..='_' => Some((cursor + 2).min(chars.len())),
        _ => None,
    }
}

fn control_sequence_end(chars: &[char], start: usize) -> Option<usize> {
    for (index, ch) in chars.iter().enumerate().skip(start) {
        if ('@'..='~').contains(ch) {
            return Some(index + 1);
        }
    }
    Some(chars.len())
}

fn string_sequence_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    while index < chars.len() {
        if chars[index] == '\u{7}' {
            return Some(index + 1);
        }
        if chars[index] == '\u{9c}' {
            return Some(index + 1);
        }
        if chars[index] == '\x1b' && chars.get(index + 1) == Some(&'\\') {
            return Some(index + 2);
        }
        index += 1;
    }
    Some(chars.len())
}

fn grapheme_char_ranges(text: &str) -> Vec<(usize, &str)> {
    text.grapheme_indices(true)
        .map(|(byte_offset, grapheme)| (text[..byte_offset].chars().count(), grapheme))
        .collect()
}

fn prev_grapheme_cursor(text: &str, cursor: usize) -> usize {
    TextInputLayout::snap_to_grapheme_boundary(text, cursor.saturating_sub(1))
}

fn next_grapheme_cursor(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.chars().count());
    for (offset, grapheme) in grapheme_char_ranges(text) {
        let end = offset + grapheme.chars().count();
        if offset >= cursor || end > cursor {
            return end;
        }
    }
    text.chars().count()
}

/// 插入离屏光标标记。
///
/// `text` 是原始文本；`cursor` 是字符光标位置。
/// 返回值用 `|` 表示光标，便于快照对照。
fn insert_cursor_marker(text: &str, cursor: usize) -> String {
    let byte_index = char_to_byte_index(text, cursor);
    let mut output = String::with_capacity(text.len() + 1);
    output.push_str(&text[..byte_index]);
    output.push('|');
    output.push_str(&text[byte_index..]);
    output
}

fn render_text_input_content(text: &str, cursor: usize) -> UiNode {
    let cursor = snap_cursor_out_of_image_ref(text, cursor);
    let Some((chip_start, chip_end)) = image_ref_starting_at(text, cursor) else {
        return UiNode::text(insert_cursor_marker(text, cursor));
    };

    let before: String = text.chars().take(chip_start).collect();
    let chip: String = text
        .chars()
        .skip(chip_start)
        .take(chip_end - chip_start)
        .collect();
    let after: String = text.chars().skip(chip_end).collect();
    let mut parts = Vec::new();
    if !before.is_empty() {
        parts.push(UiNode::text(before));
    }
    parts.push(UiNode::styled_text(
        chip,
        TextStyle {
            inverse: true,
            ..TextStyle::default()
        },
    ));
    if !after.is_empty() {
        parts.push(UiNode::text(after));
    }
    UiNode::row(parts)
}

fn render_prompt_prefixed_input(display: UiNode) -> UiNode {
    let prompt = UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion));
    match display {
        UiNode::Box {
            direction: crate::core::Direction::Column,
            mut children,
            ..
        } => {
            if children.is_empty() {
                return UiNode::row(vec![prompt]);
            }
            let first = children.remove(0);
            let mut rows = vec![UiNode::row(vec![prompt, first])];
            rows.extend(children);
            UiNode::column(rows)
        }
        other => UiNode::row(vec![prompt, other]),
    }
}

fn render_text_input_content_with_layout(
    text: &str,
    cursor: usize,
    columns: usize,
    cursor_char: &str,
    mask: &str,
    ghost_text: Option<&str>,
    max_visible_lines: Option<usize>,
) -> UiNode {
    let cursor = snap_cursor_out_of_image_ref(text, cursor);
    let layout = TextInputLayout::new(text, columns.saturating_sub(1).max(1));
    let (cursor_line, cursor_column) = layout.position_from_cursor(text, cursor);
    let start_line = layout.viewport_start_line(text, cursor, max_visible_lines);
    let line_count = layout.line_count();
    let end_line = max_visible_lines
        .filter(|value| *value > 0)
        .map(|visible| line_count.min(start_line + visible))
        .unwrap_or(line_count);

    let mut rows = Vec::new();
    for line_index in start_line..end_line {
        let Some(line) = layout.lines.get(line_index) else {
            continue;
        };
        let raw_line = chars_slice(text, line_display_start(text, line), line.end);
        let display_text = if mask.is_empty() {
            raw_line
        } else {
            mask_visual_line(&raw_line, mask, line_index + 1 == line_count)
        };

        let row = if line_index == cursor_line {
            render_cursor_line(
                &display_text,
                cursor_column,
                cursor_char,
                ghost_text
                    .filter(|_| cursor >= text.chars().count() && line_index + 1 == line_count),
            )
        } else {
            UiNode::text(display_text.trim_end().to_string())
        };
        rows.push(row);
    }

    match rows.len() {
        0 => UiNode::text(cursor_char.to_string()),
        1 => rows.remove(0),
        _ => UiNode::column(rows),
    }
}

fn mask_visual_line(line: &str, mask: &str, is_last_line: bool) -> String {
    let graphemes: Vec<&str> = line.graphemes(true).collect();
    if !is_last_line {
        return mask.repeat(graphemes.len());
    }

    let visible_count = graphemes.len().min(6);
    let mask_count = graphemes.len().saturating_sub(visible_count);
    let suffix: String = graphemes.into_iter().skip(mask_count).collect();
    format!("{}{suffix}", mask.repeat(mask_count))
}

fn render_cursor_line(
    line: &str,
    cursor_column: usize,
    cursor_char: &str,
    ghost_text: Option<&str>,
) -> UiNode {
    let mut before = String::new();
    let mut at_cursor = cursor_char.to_string();
    let mut after = String::new();
    let mut width = 0usize;
    let mut cursor_found = false;

    let grapheme_ranges = grapheme_char_ranges(line);
    let mut index = 0usize;
    let mut range_index = 0usize;
    while range_index < grapheme_ranges.len() {
        while range_index < grapheme_ranges.len() && grapheme_ranges[range_index].0 < index {
            range_index += 1;
        }
        if range_index >= grapheme_ranges.len() {
            break;
        }

        if let Some(sequence_end) = ansi_escape_sequence_end_at(line, index) {
            let sequence = chars_slice(line, index, sequence_end);
            if cursor_found {
                after.push_str(&sequence);
            } else {
                before.push_str(&sequence);
            }
            index = sequence_end;
            continue;
        }

        let (offset, grapheme) = grapheme_ranges[range_index];
        if offset != index {
            break;
        }
        if width == cursor_column {
            after.push_str(grapheme);
            cursor_found = true;
            index += grapheme.chars().count();
            range_index += 1;
            continue;
        }
        if cursor_found {
            after.push_str(grapheme);
            index += grapheme.chars().count();
            range_index += 1;
            continue;
        }
        let next_width = width + display_width_grapheme(grapheme);
        if next_width > cursor_column {
            at_cursor = grapheme.to_string();
            cursor_found = true;
        } else {
            width = next_width;
            before.push_str(grapheme);
        }
        index += grapheme.chars().count();
        range_index += 1;
    }

    let mut parts = Vec::new();
    if !before.is_empty() {
        parts.push(UiNode::text(before));
    }

    if let Some(ghost_text) = ghost_text.filter(|value| !value.is_empty()) {
        let first_ghost = ghost_text.graphemes(true).next().unwrap_or(ghost_text);
        let ghost_rest = &ghost_text[first_ghost.len()..];
        parts.push(UiNode::styled_text(
            first_ghost.to_string(),
            TextStyle {
                inverse: !cursor_char.is_empty(),
                ..TextStyle::default()
            },
        ));
        if !ghost_rest.is_empty() {
            parts.push(UiNode::styled_text(
                ghost_rest.to_string(),
                TextStyle::dim(),
            ));
        }
    } else {
        parts.push(UiNode::styled_text(
            at_cursor,
            TextStyle {
                inverse: !cursor_char.is_empty(),
                ..TextStyle::default()
            },
        ));
    }

    let trimmed_after = after.trim_end();
    if !trimmed_after.is_empty() {
        parts.push(UiNode::text(trimmed_after.to_string()));
    }
    UiNode::row(parts)
}

fn chars_slice(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{KeyCode, KeyEvent, TextInputAction, TextInputLayout, TextInputState};
    use crate::UiNode;
    use std::sync::{Mutex, OnceLock};

    static KILL_RING_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn kill_ring_test_guard() -> std::sync::MutexGuard<'static, ()> {
        let guard = KILL_RING_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("kill ring test mutex poisoned");
        super::clear_kill_ring_for_tests();
        guard
    }

    fn layout_raw_lines(text: &str, columns: usize) -> Vec<String> {
        TextInputLayout::new(text, columns)
            .lines
            .iter()
            .map(|line| super::chars_slice(text, line.start, line.end))
            .collect()
    }

    fn layout_display_lines(text: &str, columns: usize) -> Vec<String> {
        let layout = TextInputLayout::new(text, columns);
        layout
            .lines
            .iter()
            .map(|line| super::chars_slice(text, super::line_display_start(text, line), line.end))
            .collect()
    }

    #[test]
    fn image_ref_cursor_left_and_right_treat_ref_as_chip() {
        let mut input = TextInputState::with_text("see [Image #12] now", true);
        input.cursor = "see [Image #12]".chars().count();

        input.apply_key(&KeyEvent::plain(KeyCode::Left));
        assert_eq!(input.cursor, "see ".chars().count());

        input.apply_key(&KeyEvent::plain(KeyCode::Right));
        assert_eq!(input.cursor, "see [Image #12]".chars().count());
    }

    #[test]
    fn cursor_left_and_right_move_by_grapheme_cluster() {
        let text = "a👨‍👩‍👧‍👦b";
        let mut input = TextInputState::with_text(text, true);
        input.cursor = "a👨‍👩‍👧‍👦".chars().count();

        input.apply_key(&KeyEvent::plain(KeyCode::Left));
        assert_eq!(input.cursor, "a".chars().count());

        input.apply_key(&KeyEvent::plain(KeyCode::Right));
        assert_eq!(input.cursor, "a👨‍👩‍👧‍👦".chars().count());
    }

    #[test]
    fn backspace_and_delete_remove_whole_grapheme_cluster() {
        let family = "👨‍👩‍👧‍👦";
        let mut backspace = TextInputState::with_text(format!("a{family}b"), true);
        backspace.cursor = format!("a{family}").chars().count();

        backspace.apply_key(&KeyEvent::plain(KeyCode::Backspace));

        assert_eq!(backspace.text, "ab");
        assert_eq!(backspace.cursor, "a".chars().count());

        let mut delete = TextInputState::with_text(format!("a{family}b"), true);
        delete.cursor = "a".chars().count();

        delete.apply_key(&KeyEvent::plain(KeyCode::Delete));

        assert_eq!(delete.text, "ab");
        assert_eq!(delete.cursor, "a".chars().count());
    }

    #[test]
    fn combining_mark_grapheme_is_not_split_by_cursor_or_delete() {
        let text = "e\u{301}x";
        let mut input = TextInputState::with_text(text, true);
        assert_eq!(input.text, "éx");
        input.cursor = "é".chars().count();

        input.apply_key(&KeyEvent::plain(KeyCode::Left));
        assert_eq!(input.cursor, 0);

        input.apply_key(&KeyEvent::plain(KeyCode::Right));
        assert_eq!(input.cursor, "é".chars().count());

        input.apply_key(&KeyEvent::plain(KeyCode::Backspace));
        assert_eq!(input.text, "x");
        assert_eq!(input.cursor, 0);
    }

    #[test]
    fn text_input_normalizes_inserted_combining_mark_and_preserves_cursor_prefix() {
        let mut input = TextInputState::with_text("ex", true);
        input.cursor = "e".chars().count();

        input.apply_key(&KeyEvent::char('\u{301}'));

        assert_eq!(input.text, "éx");
        assert_eq!(input.cursor, "é".chars().count());
    }

    #[test]
    fn text_input_set_text_and_cursor_maps_nfd_cursor_to_nfc_prefix() {
        let mut input = TextInputState::new(true);

        input.set_text_and_cursor("a e\u{301} x", "a e\u{301}".chars().count());

        assert_eq!(input.text, "a é x");
        assert_eq!(input.cursor, "a é".chars().count());
    }

    #[test]
    fn raw_input_chunk_matches_legacy_ssh_coalesced_enter() {
        let mut input = TextInputState::new(true);

        let action = input.apply_raw_input_chunk("go\r");

        assert_eq!(action, TextInputAction::Submitted("go".to_string()));
        assert_eq!(input.text, "go");
        assert_eq!(input.cursor, "go".chars().count());
    }

    #[test]
    fn raw_input_chunk_converts_unbracketed_paste_crs_to_newlines() {
        let mut input = TextInputState::new(true);

        let action = input.apply_raw_input_chunk("first\rsecond");

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(input.text, "first\nsecond");
        assert_eq!(input.cursor, "first\nsecond".chars().count());
    }

    #[test]
    fn raw_input_chunk_keeps_backslash_cr_as_shift_enter_newline() {
        let mut input = TextInputState::new(true);

        let action = input.apply_raw_input_chunk("line\\\r");

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(input.text, "line\\\n");
        assert_eq!(input.cursor, "line\\\n".chars().count());
    }

    #[test]
    fn raw_input_chunk_treats_del_bytes_as_backspace_only() {
        let mut input = TextInputState::with_text("alpha", true);

        let action = input.apply_raw_input_chunk("\u{7f}\u{7f}");

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(input.text, "alp");
        assert_eq!(input.cursor, "alp".chars().count());
    }

    #[test]
    fn raw_input_chunk_positions_cursor_before_input_mode_character() {
        let mut input = TextInputState::new(true);

        let action = input.apply_raw_input_chunk("!");

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(input.text, "!");
        assert_eq!(input.cursor, 0);
    }

    #[test]
    fn parse_key_sequence_matches_legacy_csi_u_extended_keys() {
        let shift_enter = super::parse_key_sequence("\u{1b}[13;2u").unwrap();
        assert_eq!(shift_enter.code, KeyCode::Enter);
        assert!(shift_enter.modifiers.shift);
        assert!(!shift_enter.modifiers.ctrl);
        assert!(!shift_enter.modifiers.alt);
        assert_eq!(shift_enter.raw, "\u{1b}[13;2u");

        let escape = super::parse_key_sequence("\u{1b}[27u").unwrap();
        assert_eq!(escape.code, KeyCode::Escape);
        assert_eq!(escape.modifiers, super::KeyModifiers::default());
        assert_eq!(escape.raw, "\u{1b}[27u");

        let ctrl_shift_a = super::parse_key_sequence("\u{1b}[65;6u").unwrap();
        assert_eq!(ctrl_shift_a.code, KeyCode::Char('a'));
        assert!(ctrl_shift_a.modifiers.ctrl);
        assert!(ctrl_shift_a.modifiers.shift);
        assert!(!ctrl_shift_a.modifiers.alt);
    }

    #[test]
    fn parse_key_sequence_matches_legacy_modify_other_keys_extended_keys() {
        let shift_enter = super::parse_key_sequence("\u{1b}[27;2;13~").unwrap();
        assert_eq!(shift_enter.code, KeyCode::Enter);
        assert!(shift_enter.modifiers.shift);
        assert!(!shift_enter.modifiers.ctrl);
        assert!(!shift_enter.modifiers.alt);
        assert_eq!(shift_enter.raw, "\u{1b}[27;2;13~");

        let ctrl_shift_a = super::parse_key_sequence("\u{1b}[27;6;65~").unwrap();
        assert_eq!(ctrl_shift_a.code, KeyCode::Char('a'));
        assert!(ctrl_shift_a.modifiers.ctrl);
        assert!(ctrl_shift_a.modifiers.shift);
        assert!(!ctrl_shift_a.modifiers.alt);

        let alt_backspace = super::parse_key_sequence("\u{1b}[27;3;127~").unwrap();
        assert_eq!(alt_backspace.code, KeyCode::Backspace);
        assert!(alt_backspace.modifiers.alt);
        assert!(!alt_backspace.modifiers.ctrl);
        assert!(!alt_backspace.modifiers.shift);
    }

    #[test]
    fn crossterm_key_conversion_preserves_legacy_like_raw_sequences() {
        use crossterm::event::{
            KeyCode as CtKeyCode, KeyEvent as CtKeyEvent, KeyModifiers as CtKeyModifiers,
        };

        let plain = super::crossterm_key_to_key_event(CtKeyEvent::new(
            CtKeyCode::Char('a'),
            CtKeyModifiers::NONE,
        ));
        assert_eq!(plain.code, KeyCode::Char('a'));
        assert_eq!(plain.raw, "a");

        let ctrl_c = super::crossterm_key_to_key_event(CtKeyEvent::new(
            CtKeyCode::Char('c'),
            CtKeyModifiers::CONTROL,
        ));
        assert_eq!(ctrl_c.code, KeyCode::Char('c'));
        assert!(ctrl_c.modifiers.ctrl);
        assert_eq!(ctrl_c.raw, "\u{3}");

        let alt_b = super::crossterm_key_to_key_event(CtKeyEvent::new(
            CtKeyCode::Char('b'),
            CtKeyModifiers::ALT,
        ));
        assert_eq!(alt_b.code, KeyCode::Char('b'));
        assert!(alt_b.modifiers.alt);
        assert_eq!(alt_b.raw, "\u{1b}b");

        let shift_enter = super::crossterm_key_to_key_event(CtKeyEvent::new(
            CtKeyCode::Enter,
            CtKeyModifiers::SHIFT,
        ));
        assert_eq!(shift_enter.code, KeyCode::Enter);
        assert!(shift_enter.modifiers.shift);
        assert_eq!(shift_enter.raw, "\u{1b}[13;2u");

        let up =
            super::crossterm_key_to_key_event(CtKeyEvent::new(CtKeyCode::Up, CtKeyModifiers::NONE));
        assert_eq!(up.code, KeyCode::Up);
        assert_eq!(up.raw, "\u{1b}[A");
    }

    #[test]
    fn ctrl_a_ctrl_e_home_end_use_wrapped_visual_line_when_columns_are_available() {
        let mut input = TextInputState::with_text("abcdef", true);
        input.cursor = "abcdef".chars().count();

        input.apply_key_with_columns(
            &KeyEvent {
                code: KeyCode::Char('a'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            },
            Some(3),
        );
        assert_eq!(input.cursor, "abc".chars().count());

        input.apply_key_with_columns(
            &KeyEvent {
                code: KeyCode::Char('a'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            },
            Some(3),
        );
        assert_eq!(input.cursor, 0);

        input.apply_key_with_columns(
            &KeyEvent {
                code: KeyCode::Char('e'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            },
            Some(3),
        );
        assert_eq!(input.cursor, "abc".chars().count());

        input.apply_key_with_columns(&KeyEvent::plain(KeyCode::End), Some(3));
        assert_eq!(input.cursor, "abcdef".chars().count());

        input.apply_key_with_columns(&KeyEvent::plain(KeyCode::Home), Some(3));
        assert_eq!(input.cursor, "abc".chars().count());
    }

    #[test]
    fn ctrl_k_ctrl_u_delete_wrapped_visual_line_segments() {
        let _guard = kill_ring_test_guard();
        let mut kill_end = TextInputState::with_text("abcdef", true);
        kill_end.cursor = "abcd".chars().count();

        kill_end.apply_key_with_columns(
            &KeyEvent {
                code: KeyCode::Char('k'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            },
            Some(3),
        );

        assert_eq!(kill_end.text, "abcd");
        assert_eq!(kill_end.cursor, "abcd".chars().count());

        let mut kill_start = TextInputState::with_text("abcdef", true);
        kill_start.cursor = "abcde".chars().count();

        kill_start.apply_key_with_columns(
            &KeyEvent {
                code: KeyCode::Char('u'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            },
            Some(3),
        );

        assert_eq!(kill_start.text, "abcf");
        assert_eq!(kill_start.cursor, "abc".chars().count());
    }

    #[test]
    fn image_ref_backspace_deletes_selected_or_previous_chip() {
        let mut selected = TextInputState::with_text("[Image #1] next", true);
        selected.cursor = 0;
        selected.apply_key(&KeyEvent::plain(KeyCode::Backspace));
        assert_eq!(selected.text, "next");
        assert_eq!(selected.cursor, 0);

        let mut previous = TextInputState::with_text("before [Image #2]", true);
        previous.cursor = previous.text.chars().count();
        previous.apply_key(&KeyEvent::plain(KeyCode::Backspace));
        assert_eq!(previous.text, "before ");
        assert_eq!(previous.cursor, "before ".chars().count());
    }

    #[test]
    fn image_ref_delete_forward_deletes_whole_chip() {
        let mut input = TextInputState::with_text("see [Image #3] now", true);
        input.cursor = "see ".chars().count();

        input.apply_key(&KeyEvent::plain(KeyCode::Delete));

        assert_eq!(input.text, "see  now");
        assert_eq!(input.cursor, "see ".chars().count());
    }

    #[test]
    fn image_ref_cursor_snap_uses_nearest_chip_boundary() {
        let mut near_start = TextInputState::with_text("see [Image #12] now", true);
        near_start.cursor = "see [Im".chars().count();
        near_start.snap_cursor_out_of_image_ref();
        assert_eq!(near_start.cursor, "see ".chars().count());

        let mut near_end = TextInputState::with_text("see [Image #12] now", true);
        near_end.cursor = "see [Image #1".chars().count();
        near_end.snap_cursor_out_of_image_ref();
        assert_eq!(near_end.cursor, "see [Image #12]".chars().count());
    }

    #[test]
    fn image_ref_render_inverts_chip_at_selected_boundary() {
        let mut input = TextInputState::with_text("see [Image #7] now", true);
        input.cursor = "see ".chars().count();

        let UiNode::Box { children, .. } = input.render("placeholder") else {
            panic!("input render should be a row");
        };
        let UiNode::Box {
            children: display_parts,
            ..
        } = &children[1]
        else {
            panic!("display should be a row when image chip is selected");
        };

        assert!(matches!(
            &display_parts[0],
            UiNode::Text(node) if node.text == "see " && !node.style.inverse
        ));
        assert!(matches!(
            &display_parts[1],
            UiNode::Text(node) if node.text == "[Image #7]" && node.style.inverse
        ));
        assert!(matches!(
            &display_parts[2],
            UiNode::Text(node) if node.text == " now" && !node.style.inverse
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        assert_eq!(
            renderer.render(&input.render("placeholder")),
            "> see [Image #7] now"
        );
    }

    #[test]
    fn render_with_columns_applies_viewport_and_inverse_cursor() {
        let mut input = TextInputState::with_text("aa\nbb\ncc\ndd\nee", true);
        input.cursor = "aa\nbb\ncc".chars().count();

        let UiNode::Box {
            children: visible_rows,
            ..
        } = input.render_with_columns("placeholder", 12, "█", None, None, Some(3))
        else {
            panic!("input render should be a column");
        };

        assert_eq!(visible_rows.len(), 3);
        assert!(matches!(
            &visible_rows[0],
            UiNode::Box { children, .. }
                if matches!(&children[1], UiNode::Text(node) if node.text == "bb")
        ));
        assert!(matches!(
            &visible_rows[1],
            UiNode::Box { children, .. }
                if matches!(&children[0], UiNode::Text(node) if node.text == "cc")
                    && matches!(&children[1], UiNode::Text(node) if node.text == "█" && node.style.inverse)
        ));
        assert!(matches!(
            &visible_rows[2],
            UiNode::Text(node) if node.text == "dd"
        ));
    }

    #[test]
    fn render_with_columns_masks_wrapped_lines_like_legacy_cursor() {
        let input = TextInputState::with_text("abcdefghij", true);

        let node = input.render_with_columns("placeholder", 6, "|", Some("*"), None, None);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        assert_eq!(renderer.render(&node), "> *****\nfghij|");
    }

    #[test]
    fn render_with_columns_uses_ghost_text_at_end() {
        let input = TextInputState::with_text("hello", true);

        let UiNode::Box { children, .. } =
            input.render_with_columns("placeholder", 20, "█", None, Some(" world"), None)
        else {
            panic!("input render should be a row");
        };
        let UiNode::Box {
            children: display_parts,
            ..
        } = &children[1]
        else {
            panic!("display should be a cursor row");
        };

        assert!(matches!(
            &display_parts[0],
            UiNode::Text(node) if node.text == "hello"
        ));
        assert!(matches!(
            &display_parts[1],
            UiNode::Text(node) if node.text == " " && node.style.inverse
        ));
        assert!(matches!(
            &display_parts[2],
            UiNode::Text(node) if node.text == "world" && node.style.dim
        ));
    }

    #[test]
    fn text_input_layout_wraps_by_display_width_without_extra_blank_line() {
        let layout = TextInputLayout::new("abcdef", 3);

        assert_eq!(layout.line_count(), 2);
        assert_eq!(layout.position_from_cursor("abcdef", 3), (1, 0));
        assert_eq!(layout.position_from_cursor("abcdef", 6), (1, 3));
        assert_eq!(layout.cursor_from_position("abcdef", 0, 2), 2);
        assert_eq!(layout.cursor_from_position("abcdef", 1, 2), 5);
    }

    #[test]
    fn text_input_layout_uses_wide_character_display_columns() {
        let layout = TextInputLayout::new("你好ab", 4);

        assert_eq!(layout.line_count(), 2);
        assert_eq!(layout.position_from_cursor("你好ab", 4), (1, 2));
        assert_eq!(layout.cursor_from_position("你好ab", 0, 2), 1);
    }

    #[test]
    fn text_input_layout_uses_grapheme_clusters_for_width_and_boundaries() {
        let text = "a👨‍👩‍👧‍👦b";
        let layout = TextInputLayout::new(text, 3);
        let family_end = "a👨‍👩‍👧‍👦".chars().count();

        assert_eq!(layout.line_count(), 2);
        assert_eq!(layout.position_from_cursor(text, family_end), (1, 0));
        assert_eq!(layout.cursor_from_position(text, 0, 2), "a".chars().count());
        assert_eq!(
            TextInputLayout::snap_to_grapheme_boundary(text, "a👨".chars().count()),
            "a".chars().count()
        );
    }

    #[test]
    fn text_input_layout_treats_ansi_csi_as_zero_width_like_string_width() {
        let text = "red \x1b[31mhot\x1b[0m end";
        let hot_end = "red \x1b[31mhot\x1b[0m".chars().count();
        let layout = TextInputLayout::new(text, 20);

        assert_eq!(layout.line_count(), 1);
        assert_eq!(layout.position_from_cursor(text, hot_end), (0, 7));
        assert_eq!(
            layout.cursor_from_position(text, 0, 4),
            "red \x1b[31m".chars().count()
        );
        assert_eq!(layout.cursor_from_position(text, 0, 7), hot_end);

        let wrapped = TextInputLayout::new(text, 8);
        assert_eq!(wrapped.line_count(), 2);
        assert_eq!(
            wrapped.position_from_cursor(text, text.chars().count()),
            (1, 3)
        );
    }

    #[test]
    fn text_input_layout_treats_ansi_string_sequences_as_zero_width_like_strip_ansi() {
        let text = "pre \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ post";
        let link_end = "pre \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\"
            .chars()
            .count();
        let layout = TextInputLayout::new(text, 20);

        assert_eq!(layout.line_count(), 1);
        assert_eq!(layout.position_from_cursor(text, link_end), (0, 8));
        assert_eq!(
            layout.cursor_from_position(text, 0, 4),
            "pre \x1b]8;;https://example.com\x1b\\".chars().count()
        );

        let dcs = "a\x1bPignored payload\x1b\\b";
        let dcs_layout = TextInputLayout::new(dcs, 2);
        assert_eq!(
            dcs_layout.position_from_cursor(dcs, dcs.chars().count()),
            (0, 2)
        );
    }

    #[test]
    fn text_input_layout_matches_string_width_emoji_special_cases() {
        let single_regional_indicator = "🇺";
        let flag_pair = "🇺🇸";
        let incomplete_keycap = "1\u{fe0f}";

        let single_layout = TextInputLayout::new(single_regional_indicator, 2);
        assert_eq!(
            single_layout.position_from_cursor(
                single_regional_indicator,
                single_regional_indicator.chars().count()
            ),
            (0, 1)
        );

        let flag_layout = TextInputLayout::new(flag_pair, 2);
        assert_eq!(
            flag_layout.position_from_cursor(flag_pair, flag_pair.chars().count()),
            (0, 2)
        );

        let keycap_layout = TextInputLayout::new(incomplete_keycap, 2);
        assert_eq!(
            keycap_layout
                .position_from_cursor(incomplete_keycap, incomplete_keycap.chars().count()),
            (0, 1)
        );
    }

    #[test]
    fn text_input_layout_matches_string_width_zero_width_codepoints() {
        let text = "a\u{00ad}\u{200b}\u{2060}\u{fe0f}\u{e0061}b";
        let layout = TextInputLayout::new(text, 4);

        assert_eq!(layout.line_count(), 1);
        assert_eq!(
            layout.position_from_cursor(text, text.chars().count()),
            (0, 2)
        );
        assert_eq!(
            layout.cursor_from_position(text, 0, 1),
            "a\u{00ad}\u{200b}\u{2060}\u{fe0f}\u{e0061}".chars().count()
        );
        assert_eq!(
            layout.cursor_from_position(text, 0, 2),
            text.chars().count()
        );

        let thai_mark = "\u{0e31}";
        let thai_layout = TextInputLayout::new(thai_mark, 4);
        assert_eq!(
            thai_layout.position_from_cursor(thai_mark, thai_mark.chars().count()),
            (0, 0)
        );

        let arabic_format = "\u{0600}";
        let arabic_layout = TextInputLayout::new(arabic_format, 4);
        assert_eq!(
            arabic_layout.position_from_cursor(arabic_format, arabic_format.chars().count()),
            (0, 0)
        );
    }

    #[test]
    fn text_input_layout_matches_wrap_ansi_word_wrap_raw_lines() {
        assert_eq!(
            layout_raw_lines("abc def ghi", 3),
            vec!["abc", " ", "def", " ", "ghi"]
        );
        assert_eq!(
            layout_raw_lines("abc def ghi", 4),
            vec!["abc ", "def ", "ghi"]
        );
        assert_eq!(layout_raw_lines("abc   def", 4), vec!["abc ", "  ", "def"]);
        assert_eq!(layout_raw_lines("a  b  c", 4), vec!["a  b", "  c"]);
        assert_eq!(
            layout_raw_lines("    abcdef", 3),
            vec!["   ", " ", "abc", "def"]
        );
    }

    #[test]
    fn text_input_layout_matches_measured_text_soft_wrap_display_lines() {
        assert_eq!(
            layout_display_lines("abc def ghi", 3),
            vec!["abc", "", "def", "", "ghi"]
        );
        assert_eq!(
            layout_display_lines("abc   def", 4),
            vec!["abc ", "", "def"]
        );
        assert_eq!(layout_display_lines("a  b  c", 4), vec!["a  b", "c"]);
        assert_eq!(
            layout_display_lines("    abcdef", 3),
            vec!["   ", "", "abc", "def"]
        );
    }

    #[test]
    fn render_with_columns_positions_cursor_around_ansi_csi_like_measured_text() {
        let text = "red \x1b[31mhot\x1b[0m end";
        let mut input = TextInputState::with_text(text, true);
        input.cursor = "red \x1b[31mhot\x1b[0m".chars().count();

        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output =
            renderer.render(&input.render_with_columns("placeholder", 20, "|", None, None, None));

        assert_eq!(output, "> red \x1b[31mhot\x1b[0m| end");
    }

    #[test]
    fn text_input_layout_trims_soft_wrap_leading_whitespace_like_measured_text() {
        let text = "abc   def";
        let layout = TextInputLayout::new(text, 5);

        assert_eq!(layout.line_count(), 2);
        assert_eq!(
            layout.position_from_cursor(text, "abc  ".chars().count()),
            (1, 0)
        );
        assert_eq!(
            layout.position_from_cursor(text, "abc   ".chars().count()),
            (1, 0)
        );
        assert_eq!(
            layout.position_from_cursor(text, "abc   d".chars().count()),
            (1, 1)
        );
        assert_eq!(
            layout.cursor_from_position(text, 1, 0),
            "abc   ".chars().count()
        );
        assert_eq!(
            layout.cursor_from_position(text, 1, 1),
            "abc   d".chars().count()
        );

        let hard_wrapped_text = "abc\n  def";
        let hard_layout = TextInputLayout::new(hard_wrapped_text, 5);
        assert_eq!(
            hard_layout.position_from_cursor(hard_wrapped_text, "abc\n  ".chars().count()),
            (1, 2)
        );
        assert_eq!(
            hard_layout.cursor_from_position(hard_wrapped_text, 1, 0),
            "abc\n".chars().count()
        );
    }

    #[test]
    fn render_with_columns_trims_soft_wrap_leading_whitespace_like_measured_text() {
        let mut soft = TextInputState::with_text("abc   def", true);
        soft.cursor = "abc   def".chars().count();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let soft_output =
            renderer.render(&soft.render_with_columns("placeholder", 6, "|", None, None, None));
        assert_eq!(soft_output, "> abc\ndef|");

        let mut hard = TextInputState::with_text("abc\n  def", true);
        hard.cursor = "abc\n  def".chars().count();
        let hard_output =
            renderer.render(&hard.render_with_columns("placeholder", 6, "|", None, None, None));
        assert_eq!(hard_output, "> abc\n  def|");
    }

    #[test]
    fn text_input_layout_viewport_offsets_match_measured_text_centering() {
        let text = "aa\nbb\ncc\ndd\nee";
        let layout = TextInputLayout::new(text, 10);
        let cursor = "aa\nbb\ncc".chars().count();

        assert_eq!(layout.viewport_start_line(text, cursor, Some(3)), 1);
        assert_eq!(
            layout.viewport_char_offset(text, cursor, Some(3)),
            "aa\n".chars().count()
        );
        assert_eq!(
            layout.viewport_char_end(text, cursor, Some(3)),
            "aa\nbb\ncc\ndd\n".chars().count()
        );
        assert_eq!(layout.viewport_start_line(text, cursor, None), 0);
        assert_eq!(
            layout.viewport_char_end(text, cursor, None),
            text.chars().count()
        );
    }

    #[test]
    fn text_input_layout_offset_position_handles_hard_newline_boundaries() {
        let text = "abc\ndef";
        let layout = TextInputLayout::new(text, 10);

        assert_eq!(
            layout.position_from_cursor(text, "abc".chars().count()),
            (0, 3)
        );
        assert_eq!(
            layout.position_from_cursor(text, "abc\n".chars().count()),
            (1, 0)
        );
        assert_eq!(
            layout.cursor_from_position(text, 0, 99),
            "abc".chars().count()
        );
        assert_eq!(
            layout.cursor_from_position(text, 1, 1),
            "abc\nd".chars().count()
        );
    }

    #[test]
    fn visual_line_up_down_moves_across_soft_wrapped_lines() {
        let mut input = TextInputState::with_text("abcdef", true);
        input.cursor = 6;

        assert!(input.move_up_visual_line(5));
        assert_eq!(input.cursor, 1);

        assert!(input.move_down_visual_line(5));
        assert_eq!(input.cursor, 6);
    }

    #[test]
    fn visual_line_up_down_preserves_display_column_for_cjk_width() {
        let mut input = TextInputState::with_text("你好ab", true);
        input.cursor = "你好ab".chars().count();

        assert!(input.move_up_visual_line(4));
        assert_eq!(input.cursor, "你".chars().count());

        assert!(input.move_down_visual_line(4));
        assert_eq!(input.cursor, "你好ab".chars().count());
    }

    #[test]
    fn click_position_maps_soft_wrapped_visual_line_to_cursor() {
        let mut input = TextInputState::with_text("abcdef", true);

        input.set_cursor_from_visual_position(3, 1, 2, None);

        assert_eq!(input.cursor, "abcde".chars().count());
    }

    #[test]
    fn click_position_uses_display_width_for_cjk_columns() {
        let mut input = TextInputState::with_text("你好ab", true);

        input.set_cursor_from_visual_position(4, 0, 2, None);

        assert_eq!(input.cursor, "你".chars().count());

        input.set_cursor_from_visual_position(4, 1, 99, None);

        assert_eq!(input.cursor, "你好ab".chars().count());
    }

    #[test]
    fn click_position_accounts_for_visible_viewport_start_line() {
        let text = "aa\nbb\ncc\ndd\nee";
        let mut input = TextInputState::with_text(text, true);
        input.cursor = "aa\nbb\ncc".chars().count();

        input.set_cursor_from_visual_position(10, 2, 1, Some(3));

        assert_eq!(input.cursor, "aa\nbb\ncc\nd".chars().count());
    }

    #[test]
    fn modified_enter_inserts_newline_even_when_not_multiline_like_legacy_text_input() {
        let mut shift_enter = TextInputState::with_text("first", false);
        let action = shift_enter.apply_key(&KeyEvent {
            code: KeyCode::Enter,
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: false,
                shift: true,
            },
            raw: String::new(),
        });
        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(shift_enter.text, "first\n");
        assert_eq!(shift_enter.cursor, "first\n".chars().count());

        let mut meta_enter = TextInputState::with_text("first", false);
        let action = meta_enter.apply_key(&KeyEvent {
            code: KeyCode::Enter,
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(meta_enter.text, "first\n");
        assert_eq!(meta_enter.cursor, "first\n".chars().count());
    }

    #[test]
    fn ctrl_a_ctrl_e_home_end_move_within_logical_line() {
        let mut input = TextInputState::with_text("first line\nsecond line\nthird", true);
        input.cursor = "first line\nsecond".chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "first line\n".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "first line\nsecond line".chars().count());

        input.cursor = "first line\nse".chars().count();
        input.apply_key(&KeyEvent::plain(KeyCode::Home));
        assert_eq!(input.cursor, "first line\n".chars().count());

        input.apply_key(&KeyEvent::plain(KeyCode::End));
        assert_eq!(input.cursor, "first line\nsecond line".chars().count());
    }

    #[test]
    fn ctrl_b_ctrl_f_move_one_position_with_image_chip_awareness() {
        let mut input = TextInputState::with_text("see [Image #4] now", true);
        input.cursor = "see [Image #4]".chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "see ".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "see [Image #4]".chars().count());
    }

    #[test]
    fn meta_word_motion_and_modified_arrows_match_text_input() {
        let mut input = TextInputState::with_text("alpha beta gamma", true);
        input.cursor = 0;

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "alpha ".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Right,
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "alpha beta ".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "alpha ".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Left,
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, 0);
    }

    #[test]
    fn word_motion_splits_punctuation_like_intl_segmenter_word_boundaries() {
        let mut input = TextInputState::with_text("hello-world done", true);
        input.cursor = 0;

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "hello-".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "hello- done");
        assert_eq!(input.cursor, "hello-".chars().count());
    }

    #[test]
    fn word_motion_handles_cjk_text_as_word_like_boundaries() {
        let mut input = TextInputState::with_text("你好世界 test", true);
        input.cursor = 0;

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "你".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "你好".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.cursor, "你".chars().count());
    }

    #[test]
    fn ctrl_k_and_ctrl_u_delete_to_logical_line_boundaries() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("first line\nsecond line\nthird", true);
        input.cursor = "first line\nsec".chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('k'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "first line\nsec\nthird");
        assert_eq!(input.cursor, "first line\nsec".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('u'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "first line\n\nthird");
        assert_eq!(input.cursor, "first line\n".chars().count());
    }

    #[test]
    fn ctrl_w_and_alt_backspace_delete_previous_word() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("alpha beta gamma", true);
        input.cursor = input.text.chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "alpha beta ");
        assert_eq!(input.cursor, "alpha beta ".chars().count());

        input.apply_key(&KeyEvent {
            code: KeyCode::Backspace,
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "alpha ");
        assert_eq!(input.cursor, "alpha ".chars().count());
    }

    #[test]
    fn alt_d_deletes_next_word_without_inserting_d() {
        let mut input = TextInputState::with_text("alpha beta gamma", true);
        input.cursor = "alpha ".chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });

        assert_eq!(input.text, "alpha  gamma");
        assert_eq!(input.cursor, "alpha ".chars().count());
    }

    #[test]
    fn word_deletion_snaps_out_of_image_refs() {
        let _guard = kill_ring_test_guard();
        let mut before = TextInputState::with_text("look [Image #9] now", true);
        before.cursor = "look [Image #9]".chars().count();
        before.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(before.text, "look  now");
        assert_eq!(before.cursor, "look ".chars().count());

        let mut after = TextInputState::with_text("look [Image #9] now", true);
        after.cursor = "look ".chars().count();
        after.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(after.text, "look  now");
        assert_eq!(after.cursor, "look ".chars().count());
    }

    #[test]
    fn ctrl_y_yanks_last_kill() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("alpha beta", true);
        input.cursor = input.text.chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "alpha ");

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });

        assert_eq!(input.text, "alpha beta");
        assert_eq!(input.cursor, "alpha beta".chars().count());
    }

    #[test]
    fn consecutive_kills_accumulate_for_yank() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("alpha beta gamma", true);
        input.cursor = input.text.chars().count();

        for _ in 0..2 {
            input.apply_key(&KeyEvent {
                code: KeyCode::Char('w'),
                modifiers: super::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            });
        }
        assert_eq!(input.text, "alpha ");

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });

        assert_eq!(input.text, "alpha beta gamma");
        assert_eq!(input.cursor, "alpha beta gamma".chars().count());
    }

    #[test]
    fn ctrl_backspace_deletes_word_but_breaks_kill_accumulation_like_ts() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("alpha beta gamma", true);
        input.cursor = input.text.chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        input.apply_key(&KeyEvent {
            code: KeyCode::Backspace,
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(input.text, "alpha ");

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });

        assert_eq!(input.text, "alpha beta ");
        assert_eq!(input.cursor, "alpha beta ".chars().count());
    }

    #[test]
    fn alt_y_cycles_previous_yank() {
        let _guard = kill_ring_test_guard();
        let mut input = TextInputState::with_text("alpha beta", true);
        input.cursor = input.text.chars().count();

        input.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        input.apply_key(&KeyEvent::char('x'));
        input.apply_key(&KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });

        let mut yank_target = TextInputState::with_text("paste: ", true);
        yank_target.cursor = yank_target.text.chars().count();
        yank_target.apply_key(&KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: super::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert_eq!(yank_target.text, "paste: x");

        yank_target.apply_key(&KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: super::KeyModifiers {
                ctrl: false,
                alt: true,
                shift: false,
            },
            raw: String::new(),
        });

        assert_eq!(yank_target.text, "paste: beta");
        assert_eq!(yank_target.cursor, "paste: beta".chars().count());
    }
}
