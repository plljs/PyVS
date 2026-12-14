use std::fmt::{Display, Formatter};
use std::path::Path;

use poem_i18n::{t, t_with_params};

/// UI 渲染错误。
///
/// 该错误只表达离屏布局和输入数据问题，不包含真实终端 I/O 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiError {
    /// 视口尺寸非法。
    InvalidViewport {
        /// 错误原因。
        reason: String,
    },
    /// 组件输入非法。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },
    /// 终端 I/O 错误。
    IoError {
        /// 错误原因。
        reason: String,
    },
}

impl Display for TuiError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            TuiError::InvalidViewport { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("errors.tui.invalidViewport", &[("reason", reason.as_str())])
                )
            }
            TuiError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("errors.tui.invalidInput", &[("reason", reason.as_str())])
                )
            }
            TuiError::IoError { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("errors.tui.io", &[("reason", reason.as_str())])
                )
            }
        }
    }
}

impl TuiError {
    /// Stable machine-readable error code.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidViewport { .. } => "tui.invalid_viewport",
            Self::InvalidInput { .. } => "tui.invalid_input",
            Self::IoError { .. } => "tui.io",
        }
    }

    /// Translation key for the user-facing error.
    pub fn message_key(&self) -> &'static str {
        match self {
            Self::InvalidViewport { .. } => "errors.tui.invalidViewport",
            Self::InvalidInput { .. } => "errors.tui.invalidInput",
            Self::IoError { .. } => "errors.tui.io",
        }
    }

    /// Diagnostic reason kept separate from translated text.
    pub fn detail(&self) -> &str {
        match self {
            Self::InvalidViewport { reason }
            | Self::InvalidInput { reason }
            | Self::IoError { reason } => reason,
        }
    }

    /// Render the localized error without changing the existing Display contract.
    pub fn localized_message(&self, locale: poem_i18n::Locale) -> String {
        poem_i18n::I18nCatalog::builtin().t_with_params(
            locale,
            self.message_key(),
            &[("reason", self.detail())],
        )
    }
}

impl std::error::Error for TuiError {}

impl From<std::io::Error> for TuiError {
    fn from(err: std::io::Error) -> Self {
        TuiError::IoError {
            reason: err.to_string(),
        }
    }
}

/// 终端视口。
///
/// 该结构保存离屏渲染宽高，用于快照和后续真实终端适配。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    /// 视口宽度，单位是终端列。
    pub width: usize,
    /// 视口高度，单位是终端行。
    pub height: usize,
}

impl Viewport {
    /// 构造终端视口。
    ///
    /// `width` 是列数；`height` 是行数。
    /// 当任一值为零时返回 `TuiError::InvalidViewport`。
    pub fn new(width: usize, height: usize) -> Result<Self, TuiError> {
        if width == 0 || height == 0 {
            return Err(TuiError::InvalidViewport {
                reason: t("tui.error.viewportMustBePositive"),
            });
        }
        Ok(Self { width, height })
    }
}

// ────────────────────────────────────────────────────────────────────────────────
// 颜色系统
// ────────────────────────────────────────────────────────────────────────────────

/// 颜色值。
///
/// 支持语义色、RGB、Hex、Ansi256 和标准 ANSI 色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Color {
    /// 默认正文色。
    Text,
    /// 弱化文本色。
    Dim,
    /// 建议或当前选中项颜色。
    Suggestion,
    /// 警告色。
    Warning,
    /// 错误色。
    Error,
    /// 成功色。
    Success,
    /// 反色前景。
    InverseText,
    /// RGB 真彩色。
    Rgb(u8, u8, u8),
    /// Hex 色（不含 # 前缀）。
    Hex(u8, u8, u8),
    /// 256 色。
    Ansi256(u8),
    /// 标准 ANSI 黑色。
    AnsiBlack,
    /// 标准 ANSI 红色。
    AnsiRed,
    /// 标准 ANSI 绿色。
    AnsiGreen,
    /// 标准 ANSI 黄色。
    AnsiYellow,
    /// 标准 ANSI 蓝色。
    AnsiBlue,
    /// 标准 ANSI 品红。
    AnsiMagenta,
    /// 标准 ANSI 青色。
    AnsiCyan,
    /// 标准 ANSI 白色。
    AnsiWhite,
    /// 亮黑色。
    AnsiBlackBright,
    /// 亮红色。
    AnsiRedBright,
    /// 亮绿色。
    AnsiGreenBright,
    /// 亮黄色。
    AnsiYellowBright,
    /// 亮蓝色。
    AnsiBlueBright,
    /// 亮品红。
    AnsiMagentaBright,
    /// 亮青色。
    AnsiCyanBright,
    /// 亮白色。
    AnsiWhiteBright,
}

// 向后兼容：TuiColor 是 Color 的别名。
pub type TuiColor = Color;

/// 将颜色转换为 ANSI 前景色 SGR 代码。
///
/// `color` 是颜色值；返回值是 ANSI SGR 转义序列。
pub fn color_to_fg_ansi(color: Color) -> String {
    let color = crate::ui_color_theme::resolve_foreground_color(color);
    match color {
        Color::Text => "39".to_string(),
        Color::Dim => "90".to_string(),
        Color::Suggestion => "36".to_string(),
        Color::Warning => "33".to_string(),
        Color::Error => "31".to_string(),
        Color::Success => "32".to_string(),
        Color::InverseText => "30".to_string(),
        Color::Rgb(r, g, b) => format!("38;2;{r};{g};{b}"),
        Color::Hex(r, g, b) => format!("38;2;{r};{g};{b}"),
        Color::Ansi256(n) => format!("38;5;{n}"),
        Color::AnsiBlack => "30".to_string(),
        Color::AnsiRed => "31".to_string(),
        Color::AnsiGreen => "32".to_string(),
        Color::AnsiYellow => "33".to_string(),
        Color::AnsiBlue => "34".to_string(),
        Color::AnsiMagenta => "35".to_string(),
        Color::AnsiCyan => "36".to_string(),
        Color::AnsiWhite => "37".to_string(),
        Color::AnsiBlackBright => "90".to_string(),
        Color::AnsiRedBright => "91".to_string(),
        Color::AnsiGreenBright => "92".to_string(),
        Color::AnsiYellowBright => "93".to_string(),
        Color::AnsiBlueBright => "94".to_string(),
        Color::AnsiMagentaBright => "95".to_string(),
        Color::AnsiCyanBright => "96".to_string(),
        Color::AnsiWhiteBright => "97".to_string(),
    }
}

/// 将颜色转换为 ANSI 背景色 SGR 代码。
pub fn color_to_bg_ansi(color: Color) -> String {
    let color = crate::ui_color_theme::resolve_background_color(color);
    match color {
        Color::Text => "49".to_string(),
        Color::Dim => "100".to_string(),
        Color::Suggestion => "46".to_string(),
        Color::Warning => "43".to_string(),
        Color::Error => "41".to_string(),
        Color::Success => "42".to_string(),
        Color::InverseText => "40".to_string(),
        Color::Rgb(r, g, b) => format!("48;2;{r};{g};{b}"),
        Color::Hex(r, g, b) => format!("48;2;{r};{g};{b}"),
        Color::Ansi256(n) => format!("48;5;{n}"),
        Color::AnsiBlack => "40".to_string(),
        Color::AnsiRed => "41".to_string(),
        Color::AnsiGreen => "42".to_string(),
        Color::AnsiYellow => "43".to_string(),
        Color::AnsiBlue => "44".to_string(),
        Color::AnsiMagenta => "45".to_string(),
        Color::AnsiCyan => "46".to_string(),
        Color::AnsiWhite => "47".to_string(),
        Color::AnsiBlackBright => "100".to_string(),
        Color::AnsiRedBright => "101".to_string(),
        Color::AnsiGreenBright => "102".to_string(),
        Color::AnsiYellowBright => "103".to_string(),
        Color::AnsiBlueBright => "104".to_string(),
        Color::AnsiMagentaBright => "105".to_string(),
        Color::AnsiCyanBright => "106".to_string(),
        Color::AnsiWhiteBright => "107".to_string(),
    }
}

// ────────────────────────────────────────────────────────────────────────────────
// 文本样式
// ────────────────────────────────────────────────────────────────────────────────

/// 文本样式。
///
/// 该结构对齐 Ink `TextStyles` 的常用属性。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextStyle {
    /// 是否粗体。
    pub bold: bool,
    /// 是否弱化。
    pub dim: bool,
    /// 是否反色。
    pub inverse: bool,
    /// 是否斜体。
    pub italic: bool,
    /// 是否下划线。
    pub underline: bool,
    /// 是否删除线。
    pub strikethrough: bool,
    /// 前景色。
    pub color: Option<Color>,
    /// 背景色。
    pub background: Option<Color>,
}

impl TextStyle {
    /// 创建粗体样式。
    pub fn bold() -> Self {
        Self {
            bold: true,
            ..Self::default()
        }
    }

    /// 创建弱化样式。
    pub fn dim() -> Self {
        Self {
            dim: true,
            color: Some(Color::Dim),
            ..Self::default()
        }
    }

    /// 创建指定前景色样式。
    pub fn color(color: Color) -> Self {
        Self {
            color: Some(color),
            ..Self::default()
        }
    }

    /// 创建斜体样式。
    pub fn italic() -> Self {
        Self {
            italic: true,
            ..Self::default()
        }
    }

    /// 创建下划线样式。
    pub fn underline() -> Self {
        Self {
            underline: true,
            ..Self::default()
        }
    }

    /// 创建删除线样式。
    pub fn strikethrough() -> Self {
        Self {
            strikethrough: true,
            ..Self::default()
        }
    }

    /// 创建带背景色的样式。
    pub fn background(color: Color) -> Self {
        Self {
            background: Some(color),
            ..Self::default()
        }
    }

    /// 创建带前景色和背景色的样式。
    pub fn color_with_background(fg: Color, bg: Color) -> Self {
        Self {
            color: Some(fg),
            background: Some(bg),
            ..Self::default()
        }
    }

    /// 创建添加行样式（绿色背景）。
    pub fn added_line() -> Self {
        Self {
            color: Some(Color::AnsiWhite),
            background: Some(Color::AnsiGreen),
            ..Self::default()
        }
    }

    /// 创建删除行样式（红色背景）。
    pub fn removed_line() -> Self {
        Self {
            color: Some(Color::AnsiWhite),
            background: Some(Color::AnsiRed),
            ..Self::default()
        }
    }

    /// 合并另一个样式，覆盖非默认值。
    pub fn merge(&self, other: &TextStyle) -> TextStyle {
        TextStyle {
            bold: if other.bold { other.bold } else { self.bold },
            dim: if other.dim { other.dim } else { self.dim },
            inverse: if other.inverse {
                other.inverse
            } else {
                self.inverse
            },
            italic: if other.italic {
                other.italic
            } else {
                self.italic
            },
            underline: if other.underline {
                other.underline
            } else {
                self.underline
            },
            strikethrough: if other.strikethrough {
                other.strikethrough
            } else {
                self.strikethrough
            },
            color: other.color.or(self.color),
            background: other.background.or(self.background),
        }
    }

    /// 生成 ANSI SGR 转义序列。
    pub fn to_ansi(&self) -> String {
        let mut codes = Vec::new();
        if self.bold {
            codes.push("1".to_string());
        }
        if self.dim {
            codes.push("2".to_string());
        }
        if self.italic {
            codes.push("3".to_string());
        }
        if self.underline {
            codes.push("4".to_string());
        }
        if self.inverse {
            codes.push("7".to_string());
        }
        if self.strikethrough {
            codes.push("9".to_string());
        }
        if let Some(color) = self.color {
            codes.push(color_to_fg_ansi(color));
        }
        if let Some(bg) = self.background {
            codes.push(color_to_bg_ansi(bg));
        }
        if codes.is_empty() {
            String::new()
        } else {
            format!("\x1b[{}m", codes.join(";"))
        }
    }

    /// 生成 ANSI SGR 重置序列。
    pub fn reset_ansi() -> &'static str {
        "\x1b[0m"
    }
}

// ────────────────────────────────────────────────────────────────────────────────
// 布局枚举
// ────────────────────────────────────────────────────────────────────────────────

/// 布局方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// 横向排列。
    Row,
    /// 纵向排列。
    Column,
    /// 反向横向排列。
    RowReverse,
    /// 反向纵向排列。
    ColumnReverse,
}

/// Flex 主轴对齐。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JustifyContent {
    /// 起始对齐。
    FlexStart,
    /// 居中对齐。
    Center,
    /// 末尾对齐。
    FlexEnd,
    /// 两端对齐。
    SpaceBetween,
    /// 均匀分布（带间距）。
    SpaceAround,
    /// 完全均匀分布。
    SpaceEvenly,
}

/// Flex 交叉轴对齐。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignItems {
    /// 自动。
    Auto,
    /// 拉伸填满。
    Stretch,
    /// 起始对齐。
    FlexStart,
    /// 居中对齐。
    Center,
    /// 末尾对齐。
    FlexEnd,
}

/// Flex 换行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWrap {
    /// 不换行。
    NoWrap,
    /// 换行。
    Wrap,
    /// 反向换行。
    WrapReverse,
}

/// 定位类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionType {
    /// 相对定位。
    Relative,
    /// 绝对定位。
    Absolute,
}

/// 溢出行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// 可见溢出。
    Visible,
    /// 隐藏溢出。
    Hidden,
    /// 滚动溢出。
    Scroll,
}

/// 显示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    /// Flex 布局。
    Flex,
    /// 隐藏。
    None,
}

/// 布局边。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutEdge {
    /// 所有边。
    All,
    /// 水平边。
    Horizontal,
    /// 垂直边。
    Vertical,
    /// 左边。
    Left,
    /// 右边。
    Right,
    /// 上边。
    Top,
    /// 下边。
    Bottom,
}

/// 布局间隙方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutGutter {
    /// 所有方向。
    All,
    /// 列方向。
    Column,
    /// 行方向。
    Row,
}

/// 测量模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasureMode {
    /// 未定义（自动）。
    Undefined,
    /// 精确。
    Exactly,
    /// 最多。
    AtMost,
}

/// 布局边框样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    /// 无边框。
    None,
    /// 单线边框。
    Single,
    /// 双线边框。
    Double,
    /// 圆角边框。
    Round,
    /// 粗线边框。
    Heavy,
    /// 虚线边框。
    Dashed,
    /// 点线边框。
    Dotted,
}

impl BorderStyle {
    /// 返回边框字符集 [上, 右, 下, 左, 左上, 右上, 右下, 左下]。
    pub fn chars(self) -> Option<[&'static str; 8]> {
        match self {
            BorderStyle::None => None,
            BorderStyle::Single => Some(["─", "│", "─", "│", "┌", "┐", "┘", "└"]),
            BorderStyle::Double => Some(["═", "║", "═", "║", "╔", "╗", "╝", "╚"]),
            BorderStyle::Round => Some(["─", "│", "─", "│", "╭", "╮", "╯", "╰"]),
            BorderStyle::Heavy => Some(["━", "┃", "━", "┃", "┏", "┓", "┛", "┗"]),
            BorderStyle::Dashed => Some(["┄", "┆", "┄", "┆", "┌", "┐", "┘", "└"]),
            BorderStyle::Dotted => Some(["┈", "┊", "┈", "┊", "┌", "┐", "┘", "└"]),
        }
    }
}

/// 文本换行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextWrap {
    /// 自动换行。
    Wrap,
    /// 换行并裁剪尾部空格。
    WrapTrim,
    /// 在末尾截断。
    End,
    /// 在中间截断。
    Middle,
    /// 截断末尾并加省略号。
    TruncateEnd,
    /// 截断并加省略号。
    Truncate,
    /// 截断中间并加省略号。
    TruncateMiddle,
    /// 截断开头。
    TruncateStart,
}

// ────────────────────────────────────────────────────────────────────────────────
// 文本片段和 UI 节点（向后兼容）
// ────────────────────────────────────────────────────────────────────────────────

/// 文本片段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextNode {
    /// 文本内容。
    pub text: String,
    /// 文本样式。
    pub style: TextStyle,
    /// 超链接 (OSC 8 格式)。
    pub hyperlink: Option<String>,
}

impl TextNode {
    /// 构造普通文本片段。
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
            hyperlink: None,
        }
    }

    /// 构造带样式文本片段。
    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
            hyperlink: None,
        }
    }

    /// 构造带超链接的文本片段。
    pub fn with_hyperlink(text: impl Into<String>, hyperlink: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
            hyperlink: Some(hyperlink.into()),
        }
    }

    /// 构造带样式和超链接的文本片段。
    pub fn styled_with_hyperlink(
        text: impl Into<String>,
        style: TextStyle,
        hyperlink: impl Into<String>,
    ) -> Self {
        Self {
            text: text.into(),
            style,
            hyperlink: Some(hyperlink.into()),
        }
    }
}

/// UI 节点。
///
/// 该枚举表达可离屏渲染的终端 UI 组件树。
/// 保持与现有代码的向后兼容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiNode {
    /// 文本节点。
    Text(TextNode),
    /// 容器节点。
    Box {
        /// 布局方向。
        direction: Direction,
        /// 左侧缩进。
        padding_left: usize,
        /// 子节点。
        children: Vec<UiNode>,
    },
    /// 空行。
    EmptyLine,
}

impl UiNode {
    /// 构造普通文本节点。
    pub fn text(text: impl Into<String>) -> Self {
        UiNode::Text(TextNode::plain(text))
    }

    /// 构造带样式文本节点。
    pub fn styled_text(text: impl Into<String>, style: TextStyle) -> Self {
        UiNode::Text(TextNode::styled(text, style))
    }

    /// 构造带超链接的文本节点。
    pub fn hyperlink(text: impl Into<String>, link: impl Into<String>) -> Self {
        UiNode::Text(TextNode::with_hyperlink(text, link))
    }

    /// 构造带样式和超链接的文本节点。
    pub fn styled_hyperlink(
        text: impl Into<String>,
        style: TextStyle,
        link: impl Into<String>,
    ) -> Self {
        UiNode::Text(TextNode::styled_with_hyperlink(text, style, link))
    }

    /// 构造文件路径超链接（使用 file:// 协议）。
    pub fn file_link(path: impl Into<String>, workspace_root: Option<&Path>) -> Self {
        let path_str = path.into();
        let absolute_path = if let Some(root) = workspace_root {
            if Path::new(&path_str).is_absolute() {
                path_str.clone()
            } else {
                root.join(&path_str).to_string_lossy().to_string()
            }
        } else {
            path_str.clone()
        };
        // 转换反斜杠为斜杠，并添加正确的 file:// 前缀
        let normalized = absolute_path.replace('\\', "/");
        let link = if normalized.starts_with('/') {
            format!("file://{}", normalized) // Unix
        } else {
            format!("file:///{}", normalized) // Windows (如 C:/Users/...)
        };
        UiNode::Text(TextNode::styled_with_hyperlink(
            path_str,
            TextStyle::color(TuiColor::AnsiCyan),
            link,
        ))
    }

    /// 构造纵向容器。
    pub fn column(children: Vec<UiNode>) -> Self {
        UiNode::Box {
            direction: Direction::Column,
            padding_left: 0,
            children,
        }
    }

    /// 构造横向容器。
    pub fn row(children: Vec<UiNode>) -> Self {
        UiNode::Box {
            direction: Direction::Row,
            padding_left: 0,
            children,
        }
    }

    /// 为容器或节点增加左侧缩进。
    pub fn with_padding_left(self, padding_left: usize) -> Self {
        match self {
            UiNode::Box {
                direction,
                children,
                ..
            } => UiNode::Box {
                direction,
                padding_left,
                children,
            },
            other => UiNode::Box {
                direction: Direction::Column,
                padding_left,
                children: vec![other],
            },
        }
    }

    /// 返回该节点渲染后的行数（用于布局测量，避免重复完整渲染）。
    ///
    /// 这是一个轻量估算：Column 容器返回子节点行数之和，Row 容器返回最大子节点行数，
    /// 文本节点按 `\n` 分割计数。与 `rendered_rows_len` 不同，此方法不生成完整字符串。
    pub fn estimate_row_count(&self) -> usize {
        match self {
            UiNode::Text(text) => {
                if text.text.is_empty() {
                    1
                } else {
                    text.text.lines().count().max(1)
                }
            }
            UiNode::EmptyLine => 1,
            UiNode::Box {
                direction,
                children,
                ..
            } => match direction {
                Direction::Column | Direction::ColumnReverse => {
                    children.iter().map(|c| c.estimate_row_count()).sum()
                }
                Direction::Row | Direction::RowReverse => children
                    .iter()
                    .map(|c| c.estimate_row_count())
                    .max()
                    .unwrap_or(1),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_fg_ansi_semantic() {
        assert_eq!(color_to_fg_ansi(Color::Error), "31");
        assert_eq!(color_to_fg_ansi(Color::Success), "32");
    }

    #[test]
    fn color_fg_ansi_rgb() {
        assert_eq!(color_to_fg_ansi(Color::Rgb(255, 128, 0)), "38;2;255;128;0");
    }

    #[test]
    fn color_bg_ansi() {
        assert_eq!(color_to_bg_ansi(Color::Error), "41");
        assert_eq!(color_to_bg_ansi(Color::Rgb(0, 0, 0)), "48;2;0;0;0");
    }

    #[test]
    fn text_style_to_ansi() {
        let style = TextStyle {
            bold: true,
            color: Some(Color::Error),
            ..TextStyle::default()
        };
        assert_eq!(style.to_ansi(), "\x1b[1;31m");
    }

    #[test]
    fn text_style_full_ansi() {
        let style = TextStyle {
            bold: true,
            dim: true,
            italic: true,
            underline: true,
            inverse: true,
            strikethrough: true,
            color: Some(Color::Ansi256(42)),
            background: Some(Color::AnsiYellow),
        };
        let ansi = style.to_ansi();
        assert!(ansi.contains("1"));
        assert!(ansi.contains("2"));
        assert!(ansi.contains("3"));
        assert!(ansi.contains("4"));
        assert!(ansi.contains("7"));
        assert!(ansi.contains("9"));
        assert!(ansi.contains("38;5;42"));
        assert!(ansi.contains("43"));
    }

    #[test]
    fn border_style_chars() {
        assert!(BorderStyle::None.chars().is_none());
        let single = BorderStyle::Single.chars().unwrap();
        assert_eq!(single[0], "─");
        assert_eq!(single[4], "┌");
    }

    #[test]
    fn viewport_rejects_zero() {
        assert!(Viewport::new(0, 24).is_err());
        assert!(Viewport::new(80, 0).is_err());
        assert!(Viewport::new(80, 24).is_ok());
    }

    #[test]
    fn text_style_merge() {
        let base = TextStyle::bold();
        let override_style = TextStyle::color(Color::Error);
        let merged = base.merge(&override_style);
        assert!(merged.bold);
        assert_eq!(merged.color, Some(Color::Error));
    }

    #[test]
    fn tui_error_from_io() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "test");
        let tui_err: TuiError = io_err.into();
        assert!(matches!(tui_err, TuiError::IoError { .. }));
    }

    #[test]
    fn text_node_with_hyperlink() {
        let node = TextNode::with_hyperlink("link text", "https://example.com");
        assert_eq!(node.text, "link text");
        assert_eq!(node.hyperlink, Some("https://example.com".to_string()));
        assert_eq!(node.style, TextStyle::default());
    }

    #[test]
    fn text_node_styled_with_hyperlink() {
        let style = TextStyle::color(Color::AnsiCyan);
        let node = TextNode::styled_with_hyperlink("link", style.clone(), "file:///path/to/file");
        assert_eq!(node.text, "link");
        assert_eq!(node.hyperlink, Some("file:///path/to/file".to_string()));
        assert_eq!(node.style, style);
    }

    #[test]
    fn ui_node_hyperlink() {
        let node = UiNode::hyperlink("click me", "https://test.com");
        match node {
            UiNode::Text(text_node) => {
                assert_eq!(text_node.text, "click me");
                assert_eq!(text_node.hyperlink, Some("https://test.com".to_string()));
            }
            _ => panic!("Expected Text node"),
        }
    }

    #[test]
    fn file_link_unix_path() {
        let node = UiNode::file_link("/home/user/file.rs", None);
        match node {
            UiNode::Text(text_node) => {
                assert_eq!(text_node.text, "/home/user/file.rs");
                // Unix路径应该生成 file:///home/user/file.rs
                assert!(text_node.hyperlink.unwrap().contains("file://"));
            }
            _ => panic!("Expected Text node"),
        }
    }

    #[test]
    fn file_link_windows_path() {
        let node = UiNode::file_link("C:\\Users\\test\\file.rs", None);
        match node {
            UiNode::Text(text_node) => {
                assert_eq!(text_node.text, "C:\\Users\\test\\file.rs");
                // Windows路径应该转换为 file:///C:/Users/test/file.rs
                let link = text_node.hyperlink.unwrap();
                assert!(link.contains("file:///"));
                assert!(link.contains("C:/"));
            }
            _ => panic!("Expected Text node"),
        }
    }
}
