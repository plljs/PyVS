//! Vim 模式状态机类型。

/// 操作符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
}

impl Operator {
    pub fn from_key(key: char) -> Option<Self> {
        match key {
            'd' => Some(Self::Delete),
            'c' => Some(Self::Change),
            'y' => Some(Self::Yank),
            _ => None,
        }
    }

    pub fn key(self) -> char {
        match self {
            Self::Delete => 'd',
            Self::Change => 'c',
            Self::Yank => 'y',
        }
    }
}

/// 查找类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindType {
    F,
    T,
    FBack,
    TBack,
}

impl FindType {
    pub fn from_key(key: char) -> Option<Self> {
        match key {
            'f' => Some(Self::F),
            't' => Some(Self::T),
            'F' => Some(Self::FBack),
            'T' => Some(Self::TBack),
            _ => None,
        }
    }
}

/// 文本对象范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextObjScope {
    Inner,
    Around,
}

impl TextObjScope {
    pub fn from_key(key: char) -> Option<Self> {
        match key {
            'i' => Some(Self::Inner),
            'a' => Some(Self::Around),
            _ => None,
        }
    }
}

/// 命令状态机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandState {
    Idle,
    /// 累积计数。
    Count {
        digits: String,
    },
    /// 操作符已输入，等待动作。
    Operator {
        op: Operator,
        count: u32,
    },
    /// 操作符 + 计数。
    OperatorCount {
        op: Operator,
        count: u32,
        digits: String,
    },
    /// 操作符 + 查找。
    OperatorFind {
        op: Operator,
        count: u32,
        find: FindType,
    },
    /// 操作符 + 文本对象。
    OperatorTextObj {
        op: Operator,
        count: u32,
        scope: TextObjScope,
    },
    /// 查找动作。
    Find {
        find: FindType,
        count: u32,
    },
    /// g 前缀。
    G {
        count: u32,
    },
    /// 操作符 + g。
    OperatorG {
        op: Operator,
        count: u32,
    },
    /// 替换字符。
    Replace {
        count: u32,
    },
    /// 缩进。
    Indent {
        dir: IndentDir,
        count: u32,
    },
}

/// 缩进方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentDir {
    Right,
    Left,
}

/// Vim 模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimMode {
    Insert { inserted_text: String },
    Normal { command: CommandState },
}

impl VimMode {
    pub fn insert() -> Self {
        Self::Insert {
            inserted_text: String::new(),
        }
    }

    pub fn normal() -> Self {
        Self::Normal {
            command: CommandState::Idle,
        }
    }
}

/// 用于点重复的记录更改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedChange {
    Insert {
        text: String,
    },
    Operator {
        op: Operator,
        motion: String,
        count: u32,
    },
    OperatorTextObj {
        op: Operator,
        obj_type: String,
        scope: TextObjScope,
        count: u32,
    },
    OperatorFind {
        op: Operator,
        find: FindType,
        char: String,
        count: u32,
    },
    Replace {
        char: String,
        count: u32,
    },
    X {
        count: u32,
    },
    ToggleCase {
        count: u32,
    },
    Indent {
        dir: IndentDir,
        count: u32,
    },
    OpenLine {
        direction: OpenLineDir,
    },
    Join {
        count: u32,
    },
}

/// 开行方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenLineDir {
    Above,
    Below,
}

/// 跨命令持久化的状态。
#[derive(Debug, Clone, Default)]
pub struct PersistentState {
    pub last_change: Option<RecordedChange>,
    pub last_find: Option<(FindType, String)>,
    pub register: String,
    pub register_is_linewise: bool,
}

/// 运算结果。
#[derive(Debug, Clone)]
pub struct OpResult {
    pub text: String,
    pub offset: usize,
    pub enter_insert: bool,
}

/// 文本对象范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextObjectRange {
    pub start: usize,
    pub end: usize,
}

/// 最大计数。
pub const MAX_VIM_COUNT: u32 = 10000;
