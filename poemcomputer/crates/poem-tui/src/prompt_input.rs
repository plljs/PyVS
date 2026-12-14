use crate::{KeyCode, KeyEvent, KeyModifiers, TextInputAction, TextInputState, TuiError, UiNode};
use poem_i18n::t;
use std::time::{Duration, Instant};

/// Vim 输入模式。
///
/// 模式覆盖旧 PromptInput 中的插入和普通模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMode {
    /// 插入模式。
    Insert,
    /// 普通模式。
    Normal,
}

/// @ mention 候选项。
///
/// 候选项保存显示名和插入值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCandidate {
    /// 显示名。
    pub label: String,
    /// 插入值。
    pub value: String,
}

impl MentionCandidate {
    /// 创建候选项。
    ///
    /// `label` 是显示名；`value` 是插入值。
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// PromptInput 状态。
///
/// 状态组合多行输入、历史、粘贴、快捷键、vim 和 @ mention。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptInputState {
    /// 文本输入状态。
    pub input: TextInputState,
    /// 历史记录。
    pub history: Vec<String>,
    /// 当前历史索引。
    pub history_index: Option<usize>,
    /// Vim 模式。
    pub vim_mode: VimMode,
    /// mention 候选项。
    pub mentions: Vec<MentionCandidate>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
}

impl PromptInputState {
    /// 创建 PromptInput 状态。
    ///
    /// `multiline` 表示是否允许多行。
    pub fn new(multiline: bool) -> Self {
        Self {
            input: TextInputState::new(multiline),
            history: Vec::new(),
            history_index: None,
            vim_mode: VimMode::Insert,
            mentions: Vec::new(),
            cancelled: false,
            timeout: Duration::from_secs(2),
        }
    }

    /// 应用按键。
    ///
    /// `event` 是键盘事件；返回值表达输入动作。
    pub fn apply_key(&mut self, event: &KeyEvent) -> Result<TextInputAction, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.promptInputCancelled"),
            });
        }
        let started_at = Instant::now();
        let action = if self.vim_mode == VimMode::Normal {
            self.apply_vim_normal(event)
        } else {
            self.apply_insert(event)
        };
        if started_at.elapsed() > self.timeout {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.promptInputTimedOut"),
            });
        }
        Ok(action)
    }

    /// 粘贴文本。
    ///
    /// `text` 是粘贴内容；函数按字符插入并保留换行。
    pub fn paste(&mut self, text: &str) -> Result<(), TuiError> {
        if text.len() > 64 * 1024 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.pasteContentTooLarge"),
            });
        }
        for ch in text.chars() {
            let event = KeyEvent::char(ch);
            let _ = self.input.apply_key(&event);
        }
        Ok(())
    }

    /// 插入旧 PromptInput 图片占位符，并对齐图片 pill 后下一次输入的懒空格语义。
    pub fn paste_image_ref(&mut self, paste_id: i64) {
        self.input.insert_image_ref_like_legacy_ts(paste_id);
    }

    /// 提交当前输入。
    ///
    /// 返回值是提交文本，并写入内存历史。
    pub fn submit(&mut self) -> Option<String> {
        let text = self.input.text.trim_end().to_string();
        if text.is_empty() {
            return None;
        }
        self.history.push(text.clone());
        self.history_index = None;
        self.input.set_text("");
        Some(text)
    }

    /// 返回 mention 匹配候选。
    ///
    /// 返回值按当前光标前最近 `@` 之后的文本过滤。
    pub fn mention_matches(&self) -> Vec<&MentionCandidate> {
        let prefix = mention_prefix(&self.input.text, self.input.cursor).unwrap_or_default();
        self.mentions
            .iter()
            .filter(|candidate| candidate.label.starts_with(&prefix))
            .collect()
    }

    /// 渲染 PromptInput。
    ///
    /// 返回值包含模式、输入行和候选项。
    pub fn render(&self) -> UiNode {
        let mut rows = vec![
            UiNode::text(format!("mode: {:?}", self.vim_mode)),
            self.input.render("Type a message or /help"),
        ];
        let matches = self.mention_matches();
        if !matches.is_empty() {
            rows.push(UiNode::text(format!(
                "@ {}",
                matches
                    .iter()
                    .map(|candidate| candidate.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        UiNode::column(rows)
    }

    fn apply_insert(&mut self, event: &KeyEvent) -> TextInputAction {
        if matches!(event.code, KeyCode::Escape) {
            self.vim_mode = VimMode::Normal;
            return TextInputAction::Changed;
        }
        match event.code {
            KeyCode::Up => self.move_up_or_history_prev(),
            KeyCode::Down => self.move_down_or_history_next(),
            KeyCode::Char('p') if event.modifiers.ctrl => self.move_up_or_history_prev(),
            KeyCode::Char('n') if event.modifiers.ctrl => self.move_down_or_history_next(),
            _ => self.input.apply_key(event),
        }
    }

    fn apply_vim_normal(&mut self, event: &KeyEvent) -> TextInputAction {
        match event.code {
            KeyCode::Char('i') => {
                self.vim_mode = VimMode::Insert;
                TextInputAction::Changed
            }
            KeyCode::Char('a') => {
                self.input.cursor = self
                    .input
                    .cursor
                    .saturating_add(1)
                    .min(self.input.text.chars().count());
                self.vim_mode = VimMode::Insert;
                TextInputAction::Changed
            }
            KeyCode::Char('h') => self.input.apply_key(&KeyEvent::plain(KeyCode::Left)),
            KeyCode::Char('l') => self.input.apply_key(&KeyEvent::plain(KeyCode::Right)),
            KeyCode::Char('u')
                if event.modifiers
                    == KeyModifiers {
                        ctrl: true,
                        alt: false,
                        shift: false,
                    } =>
            {
                self.input.set_text("");
                TextInputAction::Changed
            }
            _ => TextInputAction::Ignored,
        }
    }

    fn history_prev(&mut self) -> TextInputAction {
        if self.history.is_empty() {
            return TextInputAction::Ignored;
        }
        let index = self
            .history_index
            .unwrap_or(self.history.len())
            .saturating_sub(1);
        self.history_index = Some(index);
        self.input = TextInputState::with_text(self.history[index].clone(), self.input.multiline);
        TextInputAction::Changed
    }

    fn history_next(&mut self) -> TextInputAction {
        let Some(index) = self.history_index else {
            return TextInputAction::Ignored;
        };
        if index + 1 >= self.history.len() {
            self.history_index = None;
            self.input = TextInputState::new(self.input.multiline);
        } else {
            self.history_index = Some(index + 1);
            self.input =
                TextInputState::with_text(self.history[index + 1].clone(), self.input.multiline);
        }
        TextInputAction::Changed
    }

    fn move_up_or_history_prev(&mut self) -> TextInputAction {
        if self.input.multiline && self.input.move_up_logical_line() {
            self.history_index = None;
            return TextInputAction::Changed;
        }
        self.history_prev()
    }

    fn move_down_or_history_next(&mut self) -> TextInputAction {
        if self.input.multiline && self.input.move_down_logical_line() {
            self.history_index = None;
            return TextInputAction::Changed;
        }
        self.history_next()
    }
}

fn mention_prefix(text: &str, cursor: usize) -> Option<String> {
    let prefix: String = text.chars().take(cursor).collect();
    let at = prefix.rfind('@')?;
    let value = &prefix[at + 1..];
    if value.contains(char::is_whitespace) {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_prompt_input_paste_and_submit_normalize_nfc() {
        let mut state = PromptInputState::new(true);

        state.paste("e\u{301}x").unwrap();

        assert_eq!(state.input.text, "\u{e9}x");
        assert_eq!(state.input.cursor, 2);
        assert_eq!(state.submit().as_deref(), Some("\u{e9}x"));
        assert!(state.input.text.is_empty());
        assert_eq!(state.input.cursor, 0);
    }

    #[test]
    fn legacy_prompt_input_image_paste_adds_lazy_space_before_next_printable_key() {
        let mut state = PromptInputState::new(true);

        state.paste_image_ref(1);
        let action = state.apply_key(&KeyEvent::char('n')).unwrap();

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(state.input.text, "[Image #1] n");
        assert_eq!(state.input.cursor, "[Image #1] n".chars().count());
    }

    #[test]
    fn legacy_prompt_input_image_paste_does_not_add_lazy_space_before_whitespace() {
        let mut state = PromptInputState::new(true);

        state.paste_image_ref(1);
        state.apply_key(&KeyEvent::char(' ')).unwrap();

        assert_eq!(state.input.text, "[Image #1] ");
        assert_eq!(state.input.cursor, "[Image #1] ".chars().count());
    }

    #[test]
    fn legacy_prompt_input_multi_image_paste_separates_adjacent_pills_like_ts() {
        let mut state = PromptInputState::new(true);

        state.paste_image_ref(1);
        state.paste_image_ref(2);

        assert_eq!(state.input.text, "[Image #1] [Image #2]");
        assert_eq!(state.input.cursor, "[Image #1] [Image #2]".chars().count());
    }

    #[test]
    fn legacy_prompt_input_arrows_move_within_multiline_before_history() {
        let mut state = PromptInputState::new(true);
        state.history.push("old prompt".to_string());
        state.input = TextInputState::with_text("first\nsecond", true);
        state.input.cursor = "first\nsec".chars().count();

        let action = state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.input.cursor, "fir".chars().count());
        assert_eq!(state.history_index, None);

        let action = state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.input.cursor, "first\nsec".chars().count());
        assert_eq!(state.history_index, None);
    }

    #[test]
    fn legacy_prompt_input_arrows_fall_back_to_history_at_multiline_edges() {
        let mut state = PromptInputState::new(true);
        state.history.push("older".to_string());
        state.history.push("newer".to_string());
        state.input = TextInputState::with_text("current", true);
        state.input.cursor = 0;

        let action = state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(state.input.text, "newer");
        assert_eq!(state.history_index, Some(1));

        let action = state
            .apply_key(&KeyEvent {
                code: KeyCode::Char('n'),
                modifiers: KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            })
            .unwrap();

        assert_eq!(action, TextInputAction::Changed);
        assert_eq!(state.input.text, "");
        assert_eq!(state.history_index, None);
    }
}
