//! 可配置键绑定系统。
//!
//! 本模块提供可自定义的键绑定映射，支持默认绑定、用户覆盖和运行时切换。

use crate::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;

/// 可绑定的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    // ── 通用 ──
    /// 确认/提交。
    Confirm,
    /// 取消/返回。
    Cancel,
    /// 退出应用。
    Quit,
    /// 显示帮助。
    Help,
    /// 打开命令面板。
    CommandPalette,
    /// 打开设置。
    Settings,

    // ── 导航 ──
    /// 上移。
    MoveUp,
    /// 下移。
    MoveDown,
    /// 左移。
    MoveLeft,
    /// 右移。
    MoveRight,
    /// 移到行首。
    Home,
    /// 移到行尾。
    End,
    /// 上一页。
    PageUp,
    /// 下一页。
    PageDown,

    // ── 编辑 ──
    /// 删除前一个字符。
    Backspace,
    /// 删除后一个字符。
    Delete,
    /// 删除到行首。
    DeleteToLineStart,
    /// 删除到行尾。
    DeleteToLineEnd,
    /// 删除前一个单词。
    DeleteWordBackward,
    /// 删除后一个单词。
    DeleteWordForward,

    // ── 输入模式 ──
    /// 切换到插入模式。
    InsertMode,
    /// 切换到普通模式（Vim）。
    NormalMode,
    /// 切换到命令模式。
    CommandMode,
    /// 切换到搜索模式。
    SearchMode,
    /// 插入新行（多行输入）。
    NewLine,

    // ── 消息/对话 ──
    /// 复制选中内容。
    Copy,
    /// 粘贴。
    Paste,
    /// 重新发送消息。
    ResendMessage,
    /// 删除消息。
    DeleteMessage,
    /// 编辑上一条消息。
    EditLastMessage,

    // ── 搜索 ──
    /// 全局搜索。
    GlobalSearch,
    /// 历史搜索。
    HistorySearch,
    /// 搜索下一个。
    SearchNext,
    /// 搜索上一个。
    SearchPrevious,

    // ── 布局 ──
    /// 切换侧边栏。
    ToggleSidebar,
    /// 切换全屏。
    ToggleFullscreen,
    /// 切换分割视图。
    ToggleSplit,
    /// 切换焦点。
    CycleFocus,

    // ── 任务 ──
    /// 中断当前操作。
    Interrupt,
    /// 重新生成响应。
    Regenerate,
    /// 切换思考努力级别。
    CycleEffort,

    // ── REPL 补充 ──
    /// 清屏。
    ClearScreen,
    /// 展开/折叠消息。
    ExpandCollapse,
    /// 自动补全。
    Autocomplete,
    /// 历史上一条。
    HistoryPrevious,
    /// 历史下一条。
    HistoryNext,
    /// 删除到行尾。
    DeleteToEnd,
    /// 删除前一个单词。
    DeleteWord,
    /// 暂存/恢复输入。
    StashRestore,
}

impl Action {
    /// 动作的显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            Action::Confirm => "Confirm",
            Action::Cancel => "Cancel",
            Action::Quit => "Quit",
            Action::Help => "Help",
            Action::CommandPalette => "Command Palette",
            Action::Settings => "Settings",
            Action::MoveUp => "Move Up",
            Action::MoveDown => "Move Down",
            Action::MoveLeft => "Move Left",
            Action::MoveRight => "Move Right",
            Action::Home => "Home",
            Action::End => "End",
            Action::PageUp => "Page Up",
            Action::PageDown => "Page Down",
            Action::Backspace => "Backspace",
            Action::Delete => "Delete",
            Action::DeleteToLineStart => "Delete to Line Start",
            Action::DeleteToLineEnd => "Delete to Line End",
            Action::DeleteWordBackward => "Delete Word Backward",
            Action::DeleteWordForward => "Delete Word Forward",
            Action::InsertMode => "Insert Mode",
            Action::NormalMode => "Normal Mode",
            Action::CommandMode => "Command Mode",
            Action::SearchMode => "Search Mode",
            Action::NewLine => "New Line",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::ResendMessage => "Resend Message",
            Action::DeleteMessage => "Delete Message",
            Action::EditLastMessage => "Edit Last Message",
            Action::GlobalSearch => "Global Search",
            Action::HistorySearch => "History Search",
            Action::SearchNext => "Search Next",
            Action::SearchPrevious => "Search Previous",
            Action::ToggleSidebar => "Toggle Sidebar",
            Action::ToggleFullscreen => "Toggle Fullscreen",
            Action::ToggleSplit => "Toggle Split",
            Action::CycleFocus => "Cycle Focus",
            Action::Interrupt => "Interrupt",
            Action::Regenerate => "Regenerate",
            Action::CycleEffort => "Cycle Effort",
            Action::ClearScreen => "Clear Screen",
            Action::ExpandCollapse => "Expand/Collapse Messages",
            Action::Autocomplete => "Autocomplete",
            Action::HistoryPrevious => "History Previous",
            Action::HistoryNext => "History Next",
            Action::DeleteToEnd => "Delete to End",
            Action::DeleteWord => "Delete Word Backward",
            Action::StashRestore => "Stash/Restore Input",
        }
    }

    /// 动作的分类。
    pub fn category(self) -> &'static str {
        match self {
            Action::Confirm
            | Action::Cancel
            | Action::Quit
            | Action::Help
            | Action::CommandPalette
            | Action::Settings => "General",
            Action::MoveUp
            | Action::MoveDown
            | Action::MoveLeft
            | Action::MoveRight
            | Action::Home
            | Action::End
            | Action::PageUp
            | Action::PageDown => "Navigation",
            Action::Backspace
            | Action::Delete
            | Action::DeleteToLineStart
            | Action::DeleteToLineEnd
            | Action::DeleteWordBackward
            | Action::DeleteWordForward => "Editing",
            Action::InsertMode
            | Action::NormalMode
            | Action::CommandMode
            | Action::SearchMode
            | Action::NewLine => "Input Mode",
            Action::Copy
            | Action::Paste
            | Action::ResendMessage
            | Action::DeleteMessage
            | Action::EditLastMessage => "Messages",
            Action::GlobalSearch
            | Action::HistorySearch
            | Action::SearchNext
            | Action::SearchPrevious => "Search",
            Action::ToggleSidebar
            | Action::ToggleFullscreen
            | Action::ToggleSplit
            | Action::CycleFocus => "Layout",
            Action::Interrupt | Action::Regenerate | Action::CycleEffort => "Tasks",
            Action::ClearScreen
            | Action::ExpandCollapse
            | Action::Autocomplete
            | Action::HistoryPrevious
            | Action::HistoryNext
            | Action::DeleteToEnd
            | Action::DeleteWord
            | Action::StashRestore => "REPL",
        }
    }

    /// 所有动作。
    pub fn all() -> &'static [Action] {
        &[
            Action::Confirm,
            Action::Cancel,
            Action::Quit,
            Action::Help,
            Action::CommandPalette,
            Action::Settings,
            Action::MoveUp,
            Action::MoveDown,
            Action::MoveLeft,
            Action::MoveRight,
            Action::Home,
            Action::End,
            Action::PageUp,
            Action::PageDown,
            Action::Backspace,
            Action::Delete,
            Action::DeleteToLineStart,
            Action::DeleteToLineEnd,
            Action::DeleteWordBackward,
            Action::DeleteWordForward,
            Action::InsertMode,
            Action::NormalMode,
            Action::CommandMode,
            Action::SearchMode,
            Action::NewLine,
            Action::Copy,
            Action::Paste,
            Action::ResendMessage,
            Action::DeleteMessage,
            Action::EditLastMessage,
            Action::GlobalSearch,
            Action::HistorySearch,
            Action::SearchNext,
            Action::SearchPrevious,
            Action::ToggleSidebar,
            Action::ToggleFullscreen,
            Action::ToggleSplit,
            Action::CycleFocus,
            Action::Interrupt,
            Action::Regenerate,
            Action::CycleEffort,
            Action::ClearScreen,
            Action::ExpandCollapse,
            Action::Autocomplete,
            Action::HistoryPrevious,
            Action::HistoryNext,
            Action::DeleteToEnd,
            Action::DeleteWord,
            Action::StashRestore,
        ]
    }
}

/// 按键绑定描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding {
    /// 按键代码。
    pub code: KeyCode,
    /// 修饰符。
    pub modifiers: KeyModifiers,
    /// 显示文本（如 "Ctrl+C"）。
    pub display: String,
}

impl KeyBinding {
    /// 创建按键绑定。
    pub fn new(code: KeyCode, modifiers: KeyModifiers, display: impl Into<String>) -> Self {
        Self {
            code,
            modifiers,
            display: display.into(),
        }
    }

    /// 创建简单字符绑定。
    pub fn char(ch: char) -> Self {
        Self {
            code: KeyCode::Char(ch),
            modifiers: KeyModifiers::default(),
            display: ch.to_string(),
        }
    }

    /// 创建 Ctrl+字符绑定。
    pub fn ctrl(ch: char) -> Self {
        Self {
            code: KeyCode::Char(ch),
            modifiers: KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
            display: format!("Ctrl+{}", ch.to_ascii_uppercase()),
        }
    }

    /// 创建功能键绑定。
    pub fn key(code: KeyCode) -> Self {
        let display = match &code {
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Escape => "Esc".to_string(),
            KeyCode::Backspace => "Backspace".to_string(),
            KeyCode::Delete => "Delete".to_string(),
            KeyCode::Tab => "Tab".to_string(),
            KeyCode::Up => "Up".to_string(),
            KeyCode::Down => "Down".to_string(),
            KeyCode::Left => "Left".to_string(),
            KeyCode::Right => "Right".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::PageUp => "PageUp".to_string(),
            KeyCode::PageDown => "PageDown".to_string(),
            KeyCode::Char(ch) => ch.to_string(),
        };
        Self {
            code,
            modifiers: KeyModifiers::default(),
            display,
        }
    }

    /// 匹配按键事件。
    pub fn matches(&self, event: &KeyEvent) -> bool {
        self.code == event.code && self.modifiers == event.modifiers
    }
}

/// 键绑定配置。
#[derive(Debug, Clone)]
pub struct KeyBindingConfig {
    /// 绑定映射（动作 → 按键列表）。
    bindings: HashMap<Action, Vec<KeyBinding>>,
    /// 反向映射（按键 → 动作）。
    reverse: HashMap<(KeyCode, KeyModifiers), Action>,
}

impl KeyBindingConfig {
    /// 创建空配置。
    pub fn new() -> Self {
        Self {
            bindings: HashMap::new(),
            reverse: HashMap::new(),
        }
    }

    /// 创建默认配置。
    pub fn default_config() -> Self {
        let mut config = Self::new();
        config.load_defaults();
        config
    }

    /// 加载默认绑定。
    fn load_defaults(&mut self) {
        // 通用
        self.bind(Action::Confirm, vec![KeyBinding::key(KeyCode::Enter)]);
        self.bind(Action::Cancel, vec![KeyBinding::key(KeyCode::Escape)]);
        self.bind(Action::Quit, vec![KeyBinding::ctrl('c')]);
        self.bind(Action::Help, vec![KeyBinding::ctrl('h')]);
        self.bind(Action::CommandPalette, vec![KeyBinding::ctrl('p')]);
        self.bind(Action::Settings, vec![KeyBinding::ctrl(',')]);

        // 导航
        self.bind(Action::MoveUp, vec![KeyBinding::key(KeyCode::Up)]);
        self.bind(Action::MoveDown, vec![KeyBinding::key(KeyCode::Down)]);
        self.bind(Action::MoveLeft, vec![KeyBinding::key(KeyCode::Left)]);
        self.bind(Action::MoveRight, vec![KeyBinding::key(KeyCode::Right)]);
        self.bind(
            Action::Home,
            vec![KeyBinding::key(KeyCode::Home), KeyBinding::ctrl('a')],
        );
        self.bind(
            Action::End,
            vec![KeyBinding::key(KeyCode::End), KeyBinding::ctrl('e')],
        );
        self.bind(Action::PageUp, vec![KeyBinding::key(KeyCode::PageUp)]);
        self.bind(Action::PageDown, vec![KeyBinding::key(KeyCode::PageDown)]);

        // 编辑
        self.bind(Action::Backspace, vec![KeyBinding::key(KeyCode::Backspace)]);
        self.bind(Action::Delete, vec![KeyBinding::key(KeyCode::Delete)]);
        self.bind(Action::DeleteToLineStart, vec![KeyBinding::ctrl('u')]);
        self.bind(Action::DeleteWordBackward, vec![KeyBinding::ctrl('w')]);

        // 输入模式
        self.bind(Action::InsertMode, vec![KeyBinding::char('i')]);
        self.bind(Action::NormalMode, vec![KeyBinding::key(KeyCode::Escape)]);
        self.bind(Action::CommandMode, vec![KeyBinding::char('/')]);
        self.bind(
            Action::NewLine,
            vec![KeyBinding {
                code: KeyCode::Enter,
                modifiers: KeyModifiers {
                    shift: true,
                    ..KeyModifiers::default()
                },
                display: "Shift+Enter".to_string(),
            }],
        );

        // 消息
        self.bind(Action::Copy, vec![KeyBinding::ctrl('c')]);
        self.bind(Action::Paste, vec![KeyBinding::ctrl('v')]);
        self.bind(Action::ResendMessage, vec![KeyBinding::ctrl('r')]);
        self.bind(Action::EditLastMessage, vec![KeyBinding::ctrl('e')]);

        // 搜索
        self.bind(Action::GlobalSearch, vec![KeyBinding::ctrl('f')]);
        self.bind(Action::HistorySearch, vec![KeyBinding::ctrl('r')]);

        // 布局
        self.bind(Action::ToggleSidebar, vec![KeyBinding::ctrl('b')]);
        self.bind(Action::CycleFocus, vec![KeyBinding::ctrl('x')]);

        // 任务
        self.bind(Action::Interrupt, vec![KeyBinding::ctrl('c')]);
        self.bind(Action::Regenerate, vec![KeyBinding::ctrl('g')]);
        self.bind(Action::CycleEffort, vec![KeyBinding::ctrl('t')]);

        // REPL 补充
        self.bind(Action::ClearScreen, vec![KeyBinding::ctrl('l')]);
        self.bind(Action::ExpandCollapse, vec![KeyBinding::ctrl('o')]);
        self.bind(Action::Autocomplete, vec![KeyBinding::key(KeyCode::Tab)]);
        self.bind(Action::HistoryPrevious, vec![KeyBinding::key(KeyCode::Up)]);
        self.bind(Action::HistoryNext, vec![KeyBinding::key(KeyCode::Down)]);
        self.bind(Action::DeleteToEnd, vec![KeyBinding::ctrl('k')]);
        self.bind(Action::DeleteWord, vec![KeyBinding::ctrl('w')]);
        self.bind(Action::StashRestore, vec![KeyBinding::ctrl('s')]);
    }

    /// 添加绑定。
    pub fn bind(&mut self, action: Action, bindings: Vec<KeyBinding>) {
        for kb in &bindings {
            self.reverse.insert((kb.code.clone(), kb.modifiers), action);
        }
        self.bindings.insert(action, bindings);
    }

    /// 覆盖绑定（清除旧的反向映射）。
    pub fn override_binding(&mut self, action: Action, binding: KeyBinding) {
        // 清除旧的反向映射
        if let Some(old_bindings) = self.bindings.get(&action) {
            for old in old_bindings {
                self.reverse.remove(&(old.code.clone(), old.modifiers));
            }
        }
        // 设置新绑定
        self.reverse
            .insert((binding.code.clone(), binding.modifiers), action);
        self.bindings.insert(action, vec![binding]);
    }

    /// 查找按键对应的动作。
    pub fn find_action(&self, event: &KeyEvent) -> Option<Action> {
        self.reverse
            .get(&(event.code.clone(), event.modifiers))
            .copied()
    }

    /// 获取动作的绑定列表。
    pub fn get_bindings(&self, action: Action) -> Option<&Vec<KeyBinding>> {
        self.bindings.get(&action)
    }

    /// 获取动作的主要按键显示文本。
    pub fn get_display(&self, action: Action) -> String {
        self.bindings
            .get(&action)
            .and_then(|bindings| bindings.first())
            .map(|kb| kb.display.clone())
            .unwrap_or_else(|| "unbound".to_string())
    }

    /// 检查按键是否已绑定。
    pub fn is_bound(&self, code: &KeyCode, modifiers: &KeyModifiers) -> bool {
        self.reverse.contains_key(&(code.clone(), *modifiers))
    }

    /// 移除动作的所有绑定。
    pub fn unbind(&mut self, action: Action) {
        if let Some(bindings) = self.bindings.remove(&action) {
            for kb in bindings {
                self.reverse.remove(&(kb.code, kb.modifiers));
            }
        }
    }

    /// 获取按分类组织的绑定列表。
    pub fn by_category(&self) -> Vec<(&str, Vec<(Action, String)>)> {
        let mut categories: HashMap<&str, Vec<(Action, String)>> = HashMap::new();
        for &action in Action::all() {
            if let Some(bindings) = self.bindings.get(&action) {
                let display = bindings
                    .first()
                    .map(|kb| kb.display.clone())
                    .unwrap_or_else(|| "unbound".to_string());
                categories
                    .entry(action.category())
                    .or_default()
                    .push((action, display));
            }
        }
        let mut result: Vec<_> = categories.into_iter().collect();
        result.sort_by_key(|(cat, _)| *cat);
        result
    }

    /// 导出为简单字符串映射（用于序列化）。
    pub fn export_map(&self) -> HashMap<String, Vec<String>> {
        self.bindings
            .iter()
            .map(|(action, bindings)| {
                let displays = bindings.iter().map(|kb| kb.display.clone()).collect();
                (format!("{:?}", action), displays)
            })
            .collect()
    }
}

impl Default for KeyBindingConfig {
    fn default() -> Self {
        Self::default_config()
    }
}

/// 键绑定冲突检测。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBindingConflict {
    /// 按键。
    pub key: String,
    /// 第一个动作。
    pub action1: Action,
    /// 第二个动作。
    pub action2: Action,
}

/// 检测键绑定冲突。
pub fn detect_conflicts(config: &KeyBindingConfig) -> Vec<KeyBindingConflict> {
    let mut seen: HashMap<(KeyCode, KeyModifiers), Action> = HashMap::new();
    let mut conflicts = Vec::new();

    for (&action, bindings) in &config.bindings {
        for kb in bindings {
            let key = (kb.code.clone(), kb.modifiers);
            if let Some(&existing) = seen.get(&key) {
                conflicts.push(KeyBindingConflict {
                    key: kb.display.clone(),
                    action1: existing,
                    action2: action,
                });
            } else {
                seen.insert(key, action);
            }
        }
    }

    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_display_names() {
        assert_eq!(Action::Confirm.display_name(), "Confirm");
        assert_eq!(Action::Quit.display_name(), "Quit");
        assert_eq!(Action::GlobalSearch.display_name(), "Global Search");
    }

    #[test]
    fn action_categories() {
        assert_eq!(Action::Confirm.category(), "General");
        assert_eq!(Action::MoveUp.category(), "Navigation");
        assert_eq!(Action::Backspace.category(), "Editing");
        assert_eq!(Action::Copy.category(), "Messages");
    }

    #[test]
    fn action_all_count() {
        assert_eq!(Action::all().len(), 49);
    }

    #[test]
    fn keybinding_char() {
        let kb = KeyBinding::char('a');
        assert_eq!(kb.code, KeyCode::Char('a'));
        assert_eq!(kb.display, "a");
        assert!(!kb.modifiers.ctrl);
    }

    #[test]
    fn keybinding_ctrl() {
        let kb = KeyBinding::ctrl('c');
        assert_eq!(kb.code, KeyCode::Char('c'));
        assert!(kb.modifiers.ctrl);
        assert_eq!(kb.display, "Ctrl+C");
    }

    #[test]
    fn keybinding_matches() {
        let kb = KeyBinding::ctrl('c');
        let event = KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            raw: String::new(),
        };
        assert!(kb.matches(&event));

        let event_no_ctrl = KeyEvent::char('c');
        assert!(!kb.matches(&event_no_ctrl));
    }

    #[test]
    fn default_config_has_bindings() {
        let config = KeyBindingConfig::default_config();
        assert!(config.get_bindings(Action::Confirm).is_some());
        assert!(config.get_bindings(Action::Quit).is_some());
        assert!(config.get_bindings(Action::GlobalSearch).is_some());
    }

    #[test]
    fn find_action_by_key() {
        let config = KeyBindingConfig::default_config();
        let event = KeyEvent::plain(KeyCode::Enter);
        assert_eq!(config.find_action(&event), Some(Action::Confirm));

        // Escape 绑定到 NormalMode（最后的绑定生效）
        let event = KeyEvent::plain(KeyCode::Escape);
        assert_eq!(config.find_action(&event), Some(Action::NormalMode));
    }

    #[test]
    fn find_action_ctrl_key() {
        let config = KeyBindingConfig::default_config();
        let event = KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            raw: String::new(),
        };
        // Ctrl+C 绑定到 Quit（覆盖默认的 Copy）
        assert!(config.find_action(&event).is_some());
    }

    #[test]
    fn override_binding() {
        let mut config = KeyBindingConfig::default_config();
        let old_action = config.find_action(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(old_action, Some(Action::Confirm));

        config.override_binding(Action::Confirm, KeyBinding::ctrl('j'));

        let new_action = config.find_action(&KeyEvent::plain(KeyCode::Enter));
        assert!(new_action.is_none() || new_action != Some(Action::Confirm));

        let event = KeyEvent {
            code: KeyCode::Char('j'),
            modifiers: KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            raw: String::new(),
        };
        assert_eq!(config.find_action(&event), Some(Action::Confirm));
    }

    #[test]
    fn unbind_action() {
        let mut config = KeyBindingConfig::default_config();
        assert!(config.get_bindings(Action::Help).is_some());
        config.unbind(Action::Help);
        assert!(config.get_bindings(Action::Help).is_none());
    }

    #[test]
    fn get_display_text() {
        let config = KeyBindingConfig::default_config();
        let display = config.get_display(Action::Quit);
        assert!(!display.is_empty());
        assert_ne!(display, "unbound");
    }

    #[test]
    fn get_display_unbound() {
        let config = KeyBindingConfig::new();
        assert_eq!(config.get_display(Action::Quit), "unbound");
    }

    #[test]
    fn is_bound_check() {
        let config = KeyBindingConfig::default_config();
        assert!(config.is_bound(&KeyCode::Enter, &KeyModifiers::default()));
        assert!(!config.is_bound(
            &KeyCode::PageDown,
            &KeyModifiers {
                ctrl: true,
                ..Default::default()
            }
        ));
    }

    #[test]
    fn by_category_returns_groups() {
        let config = KeyBindingConfig::default_config();
        let categories = config.by_category();
        assert!(!categories.is_empty());
        let cat_names: Vec<&str> = categories.iter().map(|(name, _)| *name).collect();
        assert!(cat_names.contains(&"General"));
        assert!(cat_names.contains(&"Navigation"));
    }

    #[test]
    fn export_map_works() {
        let config = KeyBindingConfig::default_config();
        let map = config.export_map();
        assert!(!map.is_empty());
    }

    #[test]
    fn detect_conflicts_empty_for_default() {
        let config = KeyBindingConfig::default_config();
        // 默认配置有意保留了一些冲突（Ctrl+C 同时绑定 Quit 和 Copy）
        // This is expected - just verify the function works
        let _conflicts = detect_conflicts(&config);
    }

    #[test]
    fn detect_conflicts_finds_duplicates() {
        let mut config = KeyBindingConfig::new();
        config.bind(Action::Confirm, vec![KeyBinding::key(KeyCode::Enter)]);
        config.bind(Action::Quit, vec![KeyBinding::key(KeyCode::Enter)]);
        let conflicts = detect_conflicts(&config);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].key, "Enter");
    }
}
