use crate::hooks::DoublePressState;
use crate::{
    KeyCode, KeyEvent, TextInputAction, TextInputState, TextStyle, TuiError, UiNode,
    format_pasted_text_ref, get_pasted_text_num_lines, normalize_pasted_text,
    paste_handler::{PASTE_THRESHOLD, legacy_text_length},
    text_width::{text_display_width, truncate_display_width},
};
use poem_i18n::t;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

const MAX_VIM_COUNT: usize = 10_000;
const MAX_PROMPT_UNDO_SIZE: usize = 50;
const MAX_VISIBLE_TASK_NOTIFICATIONS: usize = 3;
const MAX_VISIBLE_COMPLETIONS: usize = 8;
const TASK_NOTIFICATION_TAG: &str = "task_notification";
const SUMMARY_TAG: &str = "summary";
const STATUS_TAG: &str = "status";
const SUGGESTION_LABEL_WIDTH: usize = 32;
const SUGGESTION_DESCRIPTION_WIDTH: usize = 54;

/// 输入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    /// 插入模式。
    Insert,
    /// 普通模式（Vim）。
    Normal,
    /// 命令模式（/ 前缀）。
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindMotion {
    ForwardTo,
    BackwardTo,
    ForwardTill,
    BackwardTill,
}

impl FindMotion {
    fn reversed(self) -> Self {
        match self {
            Self::ForwardTo => Self::BackwardTo,
            Self::BackwardTo => Self::ForwardTo,
            Self::ForwardTill => Self::BackwardTill,
            Self::BackwardTill => Self::ForwardTill,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VimOperator {
    Delete,
    Change,
    Yank,
}

impl VimOperator {
    fn trigger_char(self) -> char {
        match self {
            Self::Delete => 'd',
            Self::Change => 'c',
            Self::Yank => 'y',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordedVimChange {
    Insert {
        text: String,
    },
    Operator {
        op: VimOperator,
        motion: String,
        count: usize,
    },
    OperatorFind {
        op: VimOperator,
        find: FindMotion,
        target: String,
        count: usize,
    },
    OperatorTextObject {
        op: VimOperator,
        is_inner: bool,
        object_type: char,
        count: usize,
    },
    Replace {
        replacement: String,
        count: usize,
    },
    DeleteGrapheme {
        count: usize,
    },
    ToggleCase {
        count: usize,
    },
    Indent {
        dir: char,
        count: usize,
    },
    Join {
        count: usize,
    },
    OpenLine {
        below: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptUndoEntry {
    text: String,
    cursor: usize,
    pasted_texts: Vec<PastedTextContent>,
    pasted_images: Vec<PastedImageContent>,
    next_paste_id: usize,
    pending_space_after_image: bool,
}

/// 自动补全项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// 显示文本。
    pub label: String,
    /// 插入值。
    pub value: String,
    /// 说明。
    pub description: Option<String>,
    /// 图标（单字符）。
    pub icon: Option<char>,
}

impl CompletionItem {
    /// 创建补全项。
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            description: None,
            icon: None,
        }
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置图标。
    pub fn with_icon(mut self, icon: char) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// @ mention 候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCandidateV2 {
    /// 显示名。
    pub label: String,
    /// 插入值。
    pub value: String,
    /// 类型（file, agent, tool 等）。
    pub kind: String,
}

impl MentionCandidateV2 {
    /// 创建候选项。
    pub fn new(
        label: impl Into<String>,
        value: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            kind: kind.into(),
        }
    }
}

/// PromptInput 动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptInputActionV2 {
    /// 提交文本。
    Submitted(String),
    /// 取消。
    Cancelled,
    /// 内容变更。
    Changed,
    /// 按键被忽略。
    Ignored,
    /// 命令执行。
    Command(String),
}

/// 把渲染出的纵向节点追加到已有行列表。
fn extend_rows_with_node(rows: &mut Vec<UiNode>, node: UiNode) {
    match node {
        UiNode::Box {
            direction: crate::Direction::Column,
            children,
            ..
        } => rows.extend(children),
        other => rows.push(other),
    }
}

/// 排队命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedCommand {
    /// 命令文本。
    pub text: String,
    /// 命令来源（用户输入、粘贴等）。
    pub source: String,
    /// 旧版队列 mode；普通用户输入为空，任务通知使用 `task-notification`。
    pub mode: Option<String>,
}

impl QueuedCommand {
    /// 创建排队命令。
    pub fn new(text: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            source: source.into(),
            mode: None,
        }
    }

    /// 设置旧版队列 mode。
    pub fn with_mode(mut self, mode: impl Into<String>) -> Self {
        self.mode = Some(mode.into());
        self
    }

    /// 判断是否是旧版任务通知队列项。
    pub fn is_task_notification(&self) -> bool {
        self.mode.as_deref() == Some("task-notification")
    }
}

/// 判断队列文本是否是旧版静默 idle 通知。
fn is_idle_notification_text(text: &str) -> bool {
    let trimmed = text.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return false;
    }

    let Some(type_key) = trimmed.find("\"type\"") else {
        return false;
    };
    let after_key = &trimmed[type_key + "\"type\"".len()..];
    let Some(colon) = after_key.find(':') else {
        return false;
    };
    let value = after_key[colon + 1..].trim_start();
    value.starts_with("\"idle_notification\"")
}

/// 创建旧版任务通知溢出摘要文本。
pub fn create_overflow_task_notification_message(count: usize) -> String {
    format!(
        "<{TASK_NOTIFICATION_TAG}>\n\
<{SUMMARY_TAG}>+{count} more tasks completed</{SUMMARY_TAG}>\n\
<{STATUS_TAG}>completed</{STATUS_TAG}>\n\
</{TASK_NOTIFICATION_TAG}>"
    )
}

/// 处理 PromptInput 队列预览项。
///
/// 对照旧 `PromptInputQueuedCommands.processQueuedCommands`：
/// - `{"type":"idle_notification"}` 静默处理，不在输入区预览；
/// - 普通队列项完整保留；
/// - `task-notification` 最多显示三行，超过时显示前两条和一条合成摘要。
pub fn process_queued_commands_for_preview(
    queued_commands: &[QueuedCommand],
) -> Vec<QueuedCommand> {
    let filtered_commands: Vec<QueuedCommand> = queued_commands
        .iter()
        .filter(|command| !is_idle_notification_text(&command.text))
        .cloned()
        .collect();

    let mut other_commands = Vec::new();
    let mut task_notifications = Vec::new();
    for command in filtered_commands {
        if command.is_task_notification() {
            task_notifications.push(command);
        } else {
            other_commands.push(command);
        }
    }

    if task_notifications.len() <= MAX_VISIBLE_TASK_NOTIFICATIONS {
        other_commands.extend(task_notifications);
        return other_commands;
    }

    let visible_count = MAX_VISIBLE_TASK_NOTIFICATIONS - 1;
    let overflow_count = task_notifications.len() - visible_count;
    other_commands.extend(task_notifications.into_iter().take(visible_count));
    other_commands.push(
        QueuedCommand::new(
            create_overflow_task_notification_message(overflow_count),
            "task-notification",
        )
        .with_mode("task-notification"),
    );
    other_commands
}

/// 粘贴文本内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedTextContent {
    /// 引用 ID。
    pub id: usize,
    /// 原始清理后的文本内容。
    pub content: String,
}

/// 粘贴图片内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageDimensions {
    /// 原始宽度。
    pub original_width: Option<u32>,
    /// 原始高度。
    pub original_height: Option<u32>,
    /// 展示宽度。
    pub display_width: Option<u32>,
    /// 展示高度。
    pub display_height: Option<u32>,
}

/// 粘贴图片内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImageContent {
    /// 引用 ID。
    pub id: usize,
    /// 图片内容，通常为 base64。
    pub content: String,
    /// 媒体类型。
    pub media_type: String,
    /// 文件名。
    pub filename: String,
    /// 图片尺寸元数据。
    pub dimensions: Option<ImageDimensions>,
    /// 原始来源路径。
    pub source_path: Option<String>,
}

/// PromptInput 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptInputStateV2 {
    /// 文本输入状态。
    pub input: TextInputState,
    /// 输入模式。
    pub mode: InputMode,
    /// 历史记录。
    pub history: Vec<String>,
    /// 历史索引。
    pub history_index: Option<usize>,
    /// 自动补全项。
    pub completions: Vec<CompletionItem>,
    /// 补全选中索引。
    pub completion_index: Option<usize>,
    /// 补全面板顶部偏移，用于候选数量超过可见行时滚动。
    pub completion_scroll_offset: usize,
    /// @ mention 候选。
    pub mentions: Vec<MentionCandidateV2>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
    /// 最大历史数。
    pub max_history: usize,
    /// 命令队列。
    pub command_queue: Vec<QueuedCommand>,
    /// 长文本粘贴内容，按旧 `[Pasted text #N]` 引用保存。
    pub pasted_texts: Vec<PastedTextContent>,
    /// 图片粘贴内容，按旧 `[Image #N]` 引用保存。
    pub pasted_images: Vec<PastedImageContent>,
    /// 下一个粘贴引用 ID。
    pub next_paste_id: usize,
    /// 图片 chip 后等待下一次非空白输入时自动补空格。
    pub pending_space_after_image: bool,
    /// 输入区域可用列宽，用于按旧 MeasuredText visual line 规则处理 Up/Down。
    pub input_columns: usize,
    /// 普通模式下是否正在等待 `g` 后续动作（目前用于 `gg`）。
    pub pending_g_motion: bool,
    /// 普通模式下是否正在等待 f/F/t/T 的目标字符。
    pending_find_motion: Option<FindMotion>,
    /// 最近一次 f/F/t/T 查找，用于 `;` 和 `,` 重复。
    last_find_motion: Option<(FindMotion, String)>,
    /// 普通模式下是否正在等待 `r` 的替换字符。
    pending_replace: bool,
    /// 普通模式下累计的 count 前缀；`0` 不作为首位 count，而是行首 motion。
    pending_count: Option<usize>,
    /// 普通模式下是否正在等待 d/c/y 后续输入。
    pending_operator: Option<VimOperator>,
    /// 普通模式下是否正在累计 operator 后 motion count，例如 `d2w`。
    pending_operator_motion_count: Option<usize>,
    /// 普通模式下是否正在等待 operator 后 `g` 的后续 motion，例如 `dgg`。
    pending_operator_g_motion: bool,
    /// 普通模式下是否正在等待 operator find 的目标字符，例如 `dfx`。
    pending_operator_find_motion: Option<FindMotion>,
    /// 普通模式下是否正在等待 operator text object 类型，例如 `ciw`。
    pending_operator_text_object_inner: Option<bool>,
    /// 普通模式下是否正在等待 `>`/`<` 的第二个同向字符。
    pending_indent_dir: Option<char>,
    /// Vim register 内容；当前最小闭环用于 linewise dd/cc/yy。
    vim_register: String,
    /// Vim register 是否为 linewise。
    vim_register_linewise: bool,
    /// 最近一次可由 `.` 重放的 Vim 普通模式变更。
    last_vim_change: Option<RecordedVimChange>,
    /// 当前是否正在执行 `.` 重放，避免重放过程覆盖 last change。
    replaying_vim_change: bool,
    /// INSERT 模式中累计的文本，用于退出 INSERT 后支持 `.` 重放。
    vim_inserted_text: String,
    /// PromptInput 级编辑撤销栈，对应旧 useInputBuffer 的文本/光标/粘贴内容快照。
    undo_stack: Vec<PromptUndoEntry>,
    /// 当前按键不应记录 undo 快照，例如普通模式 `u` 正在恢复旧状态。
    skip_next_undo_snapshot: bool,
    /// 空输入 Ctrl-C 的双击退出检测，对应旧 useTextInput 的 onExitMessage/onExit。
    ctrl_c_exit_press: DoublePressState,
    /// 空输入 Ctrl-D 的双击退出检测，对应旧 useTextInput 的 onExitMessage/onExit。
    ctrl_d_exit_press: DoublePressState,
    /// 最近一次退出提示按键；上层可据此渲染 `Ctrl-C`/`Ctrl-D` 再按一次退出。
    pending_exit_message_key: Option<String>,
}

impl PromptInputStateV2 {
    /// 创建 PromptInput。
    pub fn new(multiline: bool) -> Self {
        Self {
            input: TextInputState::new(multiline),
            mode: InputMode::Insert,
            history: Vec::new(),
            history_index: None,
            completions: Vec::new(),
            completion_index: None,
            completion_scroll_offset: 0,
            mentions: Vec::new(),
            cancelled: false,
            timeout: Duration::from_secs(2),
            max_history: 100,
            command_queue: Vec::new(),
            pasted_texts: Vec::new(),
            pasted_images: Vec::new(),
            next_paste_id: 1,
            pending_space_after_image: false,
            input_columns: 80,
            pending_g_motion: false,
            pending_find_motion: None,
            last_find_motion: None,
            pending_replace: false,
            pending_count: None,
            pending_operator: None,
            pending_operator_motion_count: None,
            pending_operator_g_motion: false,
            pending_operator_find_motion: None,
            pending_operator_text_object_inner: None,
            pending_indent_dir: None,
            vim_register: String::new(),
            vim_register_linewise: false,
            last_vim_change: None,
            replaying_vim_change: false,
            vim_inserted_text: String::new(),
            undo_stack: Vec::new(),
            skip_next_undo_snapshot: false,
            ctrl_c_exit_press: DoublePressState::new(1000),
            ctrl_d_exit_press: DoublePressState::new(1000),
            pending_exit_message_key: None,
        }
    }

    /// 创建带旧粘贴引用内容的 PromptInput。
    ///
    /// `multiline` 表示是否允许多行输入；`pasted_texts` 是旧 `[Pasted text #N]`
    /// 引用对应的内容。返回值只用于需要展开/折叠粘贴引用的外部编辑器路径，不会修改磁盘。
    pub fn with_pasted_texts(multiline: bool, pasted_texts: Vec<PastedTextContent>) -> Self {
        let mut state = Self::new(multiline);
        state.pasted_texts = pasted_texts;
        state
    }

    /// 设置输入区域可用列宽。
    ///
    /// 旧 TextInput 的 Cursor.fromText 会使用 `columns - 1` 计算 wrapped lines，
    /// 这里保存上层根据 viewport 估算出的输入列宽，供方向键 visual line 移动使用。
    pub fn set_input_columns(&mut self, columns: usize) {
        self.input_columns = columns.max(1);
    }

    /// 返回渲染器和点击定位共同使用的有效列宽。
    pub fn effective_input_columns(&self) -> usize {
        self.input_columns.saturating_add(1).max(1)
    }

    /// 按输入区域内的点击坐标定位光标。
    ///
    /// 复刻旧 PromptInput 的 click-to-position-cursor：点击坐标相对输入文本
    /// 区域，行号会叠加当前输入 viewport 起始行，再按 MeasuredText 包裹模型
    /// 反算成文本光标。
    pub fn set_cursor_from_input_click(
        &mut self,
        local_row: usize,
        local_column: usize,
        max_visible_lines: Option<usize>,
    ) {
        self.input.set_cursor_from_visual_position(
            self.effective_input_columns(),
            local_row,
            local_column,
            max_visible_lines,
        );
    }

    /// 添加命令到队列。
    pub fn enqueue(&mut self, text: impl Into<String>, source: impl Into<String>) {
        self.command_queue.push(QueuedCommand::new(text, source));
    }

    /// 从队列取出下一个命令。
    pub fn dequeue(&mut self) -> Option<QueuedCommand> {
        if self.command_queue.is_empty() {
            None
        } else {
            Some(self.command_queue.remove(0))
        }
    }

    /// 队列长度。
    pub fn queue_len(&self) -> usize {
        self.command_queue.len()
    }

    /// 清空队列。
    pub fn clear_queue(&mut self) {
        self.command_queue.clear();
    }

    /// 设置自动补全项。
    pub fn with_completions(mut self, completions: Vec<CompletionItem>) -> Self {
        self.completions = completions;
        self.completion_scroll_offset = 0;
        self
    }

    /// 设置 mention 候选。
    pub fn with_mentions(mut self, mentions: Vec<MentionCandidateV2>) -> Self {
        self.mentions = mentions;
        self
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) -> Result<PromptInputActionV2, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.promptInputCancelled"),
            });
        }

        let before = self.undo_entry();

        // 如果补全面板打开，优先处理补全导航
        if self.completion_index.is_some() {
            let action = self.apply_completion_key(event);
            self.record_undo_if_content_changed(before, &action);
            return Ok(action);
        }

        let action = match self.mode {
            InputMode::Insert => self.apply_insert_key(event),
            InputMode::Normal => self.apply_normal_key(event),
            InputMode::Command => self.apply_command_key(event),
        }?;
        self.record_undo_if_content_changed(before, &action);
        Ok(action)
    }

    /// 粘贴文本。
    pub fn paste(&mut self, text: &str) -> Result<(), TuiError> {
        if text.len() > 64 * 1024 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.pasteContentTooLarge"),
            });
        }
        let before = self.undo_entry();
        let mut text = normalize_pasted_text(text);
        self.pending_space_after_image = false;
        if self.input.text.is_empty() && text.starts_with('!') {
            self.mode = InputMode::Command;
            text = text.chars().skip(1).collect();
        }
        let num_lines = get_pasted_text_num_lines(&text);
        let max_visible_paste_lines = 2;

        if legacy_text_length(&text) > PASTE_THRESHOLD || num_lines > max_visible_paste_lines {
            let id = self.next_paste_id;
            self.next_paste_id += 1;
            self.pasted_texts
                .push(PastedTextContent { id, content: text });
            self.insert_text_at_cursor(&format_pasted_text_ref(id, num_lines));
        } else {
            self.insert_text_at_cursor(&text);
        }
        self.push_undo_if_changed(before);
        Ok(())
    }

    /// 粘贴图片并插入旧 `[Image #N]` 引用。
    pub fn paste_image(
        &mut self,
        content: impl Into<String>,
        media_type: Option<&str>,
        filename: Option<&str>,
        source_path: Option<&str>,
    ) -> usize {
        self.paste_image_with_dimensions(content, media_type, filename, None, source_path)
    }

    /// 粘贴图片并保存尺寸元数据。
    pub fn paste_image_with_dimensions(
        &mut self,
        content: impl Into<String>,
        media_type: Option<&str>,
        filename: Option<&str>,
        dimensions: Option<ImageDimensions>,
        source_path: Option<&str>,
    ) -> usize {
        let before = self.undo_entry();
        self.enter_insert_mode();
        let id = self.next_paste_id;
        self.next_paste_id += 1;
        self.pasted_images.push(PastedImageContent {
            id,
            content: content.into(),
            media_type: media_type.unwrap_or("image/png").to_string(),
            filename: filename.unwrap_or("Pasted image").to_string(),
            dimensions,
            source_path: source_path.map(ToString::to_string),
        });
        let prefix = if self.pending_space_after_image {
            " "
        } else {
            ""
        };
        self.insert_text_at_cursor(&format!("{prefix}{}", crate::format_image_ref(id)));
        self.pending_space_after_image = true;
        self.push_undo_if_changed(before);
        id
    }

    /// 根据当前输入文本裁剪没有 `[Image #N]` 引用的图片内容。
    pub fn prune_unreferenced_images(&mut self, input: &str) {
        let referenced = parse_image_ref_ids(input);
        self.pasted_images
            .retain(|image| referenced.contains(&image.id));
    }

    /// 展开旧 `[Pasted text #N]` 文本引用。
    ///
    /// 图片引用不在这里内联；旧实现也只展开 text pasted contents。
    pub fn expand_pasted_text_refs(&self, input: &str) -> String {
        let refs = parse_pasted_text_refs(input);
        if refs.is_empty() {
            return input.to_string();
        }

        let mut expanded = input.to_string();
        for reference in refs.into_iter().rev() {
            let Some(content) = self
                .pasted_texts
                .iter()
                .find(|content| content.id == reference.id)
            else {
                continue;
            };
            expanded.replace_range(reference.start..reference.end, &content.content);
        }
        expanded
    }

    /// 回折外部编辑器中展开但未修改的 pasted text 内容。
    ///
    /// 旧 promptEditor 只做精确字符串匹配：如果编辑后的 prompt 中仍存在原粘贴
    /// 内容，就替换回 `[Pasted text #N]` 引用；用户修改过的粘贴内容不会回折。
    pub fn recollapse_pasted_text_content(&self, edited_prompt: &str) -> String {
        recollapse_pasted_text_content(edited_prompt, &self.pasted_texts)
    }

    /// 提交当前输入。
    pub fn submit(&mut self) -> Option<String> {
        let text = self.input.text.trim_end().to_string();
        if text.is_empty() {
            return None;
        }
        self.history.push(text.clone());
        if self.history.len() > self.max_history {
            self.history.remove(0);
        }
        self.history_index = None;
        self.input.set_text("");
        self.clear_undo_stack();
        Some(text)
    }

    /// 返回最近一次空输入退出提示按键。
    ///
    /// 旧 `useTextInput` 通过 `onExitMessage(show, key)` 触发上层提示；Rust 状态机没有
    /// React side effect，因此把该副作用保存在输入状态中，供宿主 UI 渲染或测试断言。
    pub fn pending_exit_message_key(&self) -> Option<&str> {
        self.pending_exit_message_key.as_deref()
    }

    /// 返回 mention 匹配。
    pub fn mention_matches(&self) -> Vec<&MentionCandidateV2> {
        let prefix = mention_prefix(&self.input.text, self.input.cursor).unwrap_or_default();
        self.mentions
            .iter()
            .filter(|c| c.label.starts_with(&prefix))
            .collect()
    }

    /// 返回命令匹配。
    pub fn command_matches(&self) -> Vec<&str> {
        if !self.input.text.starts_with('/') {
            return Vec::new();
        }
        let needle = &self.input.text[1..];
        let commands = [
            "help", "doctor", "clear", "exit", "quit", "settings", "model", "theme",
        ];
        commands
            .iter()
            .filter(|cmd| cmd.starts_with(needle))
            .copied()
            .collect()
    }

    /// 渲染 PromptInput。
    pub fn render(&self) -> UiNode {
        self.render_with_mode_indicator(true, true)
    }

    /// 渲染 PromptInput，但不包含模式指示器。
    ///
    /// CLI REPL 外层已经渲染 `NORMAL` / `CMD` 指示器时使用该入口，
    /// 避免重复显示模式，同时保留 wrapped input 的多行结构。
    pub fn render_without_mode_indicator(&self) -> UiNode {
        self.render_with_mode_indicator(false, true)
    }

    /// 渲染不含模式标签的输入框，并显式控制离屏逻辑光标。
    pub fn render_without_mode_indicator_with_cursor(&self, cursor_visible: bool) -> UiNode {
        self.render_with_mode_indicator(false, cursor_visible)
    }

    /// 按当前输入列宽渲染 PromptInput。
    fn render_with_mode_indicator(
        &self,
        include_mode_indicator: bool,
        cursor_visible: bool,
    ) -> UiNode {
        let mut rows = Vec::new();

        // 模式指示器
        let mode_str = match self.mode {
            InputMode::Insert => "",
            InputMode::Normal => "[NORMAL] ",
            InputMode::Command => "[CMD] ",
        };
        if include_mode_indicator && !mode_str.is_empty() {
            rows.push(UiNode::styled_text(
                mode_str,
                TextStyle::color(crate::TuiColor::Warning),
            ));
        }

        // 输入行
        let placeholder = if self.input.text.starts_with('/') {
            "Type a command..."
        } else {
            "Type a message or /help"
        };
        extend_rows_with_node(
            &mut rows,
            self.input.render_with_columns(
                placeholder,
                self.effective_input_columns(),
                if cursor_visible { "|" } else { "" },
                None,
                None,
                None,
            ),
        );

        // 队列预览
        let queued_commands = process_queued_commands_for_preview(&self.command_queue);
        if !queued_commands.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.96fc07067a9d",
                    &[("p0", &format!("{}", queued_commands.len()))],
                ),
                TextStyle::dim(),
            ));
            for command in queued_commands {
                rows.push(UiNode::styled_text(
                    format!("> {}", command.text),
                    TextStyle::dim(),
                ));
            }
        }

        // 补全面板
        if let Some(idx) = self.completion_index
            && !self.completions.is_empty()
        {
            let total = self.completions.len();
            let start = self.completion_scroll_offset.min(total.saturating_sub(1));
            let end = (start + MAX_VISIBLE_COMPLETIONS).min(total);
            if start > 0 {
                rows.push(UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.54f4c75150e2",
                        &[("p0", &format!("{start}"))],
                    ),
                    TextStyle::dim(),
                ));
            }
            for (i, item) in self.completions[start..end].iter().enumerate() {
                let absolute_index = start + i;
                let pointer = if absolute_index == idx { "> " } else { "  " };
                let icon = item
                    .icon
                    .filter(|icon| !item.label.starts_with(*icon))
                    .map(|c| format!("{c} "))
                    .unwrap_or_default();
                // 行内布局：指针(2) + 图标 + 命令名 + 空白 + 右对齐的说明。
                // 说明靠右对齐到行尾（不再紧跟在命令名后面），所有行的说明结束在同一列。
                let row_width = self
                    .effective_input_columns()
                    .saturating_sub(2 + crate::text_width::text_display_width(&icon));
                let layout = crate::completion_layout::layout_completion_row(
                    &item.label,
                    item.description.as_deref(),
                    row_width,
                    SUGGESTION_LABEL_WIDTH,
                    // 说明靠右对齐到行尾，所以不再另设上限，只受终端宽度约束。
                    usize::MAX,
                );
                let style = if absolute_index == idx {
                    TextStyle::color(crate::TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                let mut parts = vec![
                    UiNode::styled_text(pointer, style.clone()),
                    UiNode::styled_text(icon, TextStyle::dim()),
                    UiNode::styled_text(layout.label, style),
                ];
                if let Some(desc) = layout.description {
                    parts.push(UiNode::text(" ".repeat(layout.gap)));
                    parts.push(UiNode::styled_text(desc, TextStyle::dim()));
                }
                rows.push(UiNode::row(parts));
            }
            if end < total {
                rows.push(UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.12fa63833a25",
                        &[("p0", &format!("{}", total - end))],
                    ),
                    TextStyle::dim(),
                ));
            }
        }

        // mention 匹配
        let mentions = self.mention_matches();
        if !mentions.is_empty() && self.completion_index.is_none() {
            rows.push(UiNode::EmptyLine);
            for m in mentions.iter().take(5) {
                rows.push(UiNode::row(vec![
                    UiNode::styled_text("@", TextStyle::color(crate::TuiColor::Suggestion)),
                    UiNode::styled_text(
                        truncate_with_ellipsis(&m.label, SUGGESTION_LABEL_WIDTH),
                        TextStyle::default(),
                    ),
                    UiNode::styled_text(format!(" [{}]", m.kind), TextStyle::dim()),
                ]));
            }
        }

        UiNode::column(rows)
    }

    fn apply_insert_key(&mut self, event: &KeyEvent) -> Result<PromptInputActionV2, TuiError> {
        match event.code {
            KeyCode::Char('c') if event.modifiers.ctrl => Ok(self.handle_ctrl_c()),
            KeyCode::Char('d') if event.modifiers.ctrl => Ok(self.handle_ctrl_d()),
            KeyCode::Escape => {
                self.clear_exit_message();
                self.switch_to_normal_mode_from_insert();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Up => {
                self.clear_exit_message();
                if self.input.text.is_empty()
                    || !(self.input.multiline && self.input.move_up_visual_line(self.input_columns))
                {
                    self.history_prev();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Down => {
                self.clear_exit_message();
                if self.input.text.is_empty()
                    || !(self.input.multiline
                        && self.input.move_down_visual_line(self.input_columns))
                {
                    self.history_next();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Tab => {
                self.clear_exit_message();
                self.trigger_completion();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('/') if self.input.text.is_empty() => {
                self.clear_exit_message();
                self.mode = InputMode::Command;
                self.input.set_text("/");
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char(ch) if !event.modifiers.ctrl && !event.modifiers.alt => {
                self.clear_exit_message();
                let mut inserted = String::new();
                if self.pending_space_after_image && !ch.is_whitespace() {
                    self.insert_text_at_cursor(" ");
                    inserted.push(' ');
                }
                self.pending_space_after_image = false;
                let action = self
                    .input
                    .apply_key_with_columns(event, Some(self.input_columns));
                match action {
                    TextInputAction::Changed => {
                        inserted.push(ch);
                        self.vim_inserted_text.push_str(&inserted);
                        Ok(PromptInputActionV2::Changed)
                    }
                    _ => Ok(PromptInputActionV2::Ignored),
                }
            }
            _ => {
                self.clear_exit_message();
                self.pending_space_after_image = false;
                let action = self
                    .input
                    .apply_key_with_columns(event, Some(self.input_columns));
                match action {
                    TextInputAction::Submitted(text) => Ok(PromptInputActionV2::Submitted(text)),
                    TextInputAction::Cancelled => Ok(PromptInputActionV2::Cancelled),
                    TextInputAction::Changed => {
                        if matches!(event.code, KeyCode::Backspace | KeyCode::Delete)
                            && !self.vim_inserted_text.is_empty()
                        {
                            let trim_to = prev_grapheme_start(
                                &self.vim_inserted_text,
                                self.vim_inserted_text.chars().count(),
                            )
                            .unwrap_or(0);
                            let byte_index = char_to_byte_index(&self.vim_inserted_text, trim_to);
                            self.vim_inserted_text.truncate(byte_index);
                        }
                        Ok(PromptInputActionV2::Changed)
                    }
                    TextInputAction::Ignored => Ok(PromptInputActionV2::Ignored),
                }
            }
        }
    }

    fn handle_ctrl_c(&mut self) -> PromptInputActionV2 {
        if !self.input.text.is_empty() {
            self.input.set_text("");
            self.history_index = None;
            self.pending_space_after_image = false;
            self.clear_undo_stack();
            self.ctrl_c_exit_press.reset();
            self.ctrl_d_exit_press.reset();
            self.pending_exit_message_key = None;
            return PromptInputActionV2::Changed;
        }

        self.ctrl_c_exit_press.press();
        self.ctrl_d_exit_press.reset();
        if self.ctrl_c_exit_press.is_double {
            self.pending_exit_message_key = None;
            PromptInputActionV2::Cancelled
        } else {
            self.pending_exit_message_key = Some("Ctrl-C".to_string());
            PromptInputActionV2::Changed
        }
    }

    fn handle_ctrl_d(&mut self) -> PromptInputActionV2 {
        if !self.input.text.is_empty() {
            self.clear_exit_message();
            let action = self.input.apply_key_with_columns(
                &KeyEvent {
                    code: KeyCode::Char('d'),
                    modifiers: crate::KeyModifiers {
                        ctrl: true,
                        alt: false,
                        shift: false,
                    },
                    raw: String::new(),
                },
                Some(self.input_columns),
            );
            return match action {
                TextInputAction::Changed => PromptInputActionV2::Changed,
                TextInputAction::Ignored => PromptInputActionV2::Ignored,
                TextInputAction::Submitted(text) => PromptInputActionV2::Submitted(text),
                TextInputAction::Cancelled => PromptInputActionV2::Cancelled,
            };
        }

        self.ctrl_d_exit_press.press();
        self.ctrl_c_exit_press.reset();
        if self.ctrl_d_exit_press.is_double {
            self.pending_exit_message_key = None;
            PromptInputActionV2::Cancelled
        } else {
            self.pending_exit_message_key = Some("Ctrl-D".to_string());
            PromptInputActionV2::Changed
        }
    }

    fn clear_exit_message(&mut self) {
        self.pending_exit_message_key = None;
        self.ctrl_c_exit_press.reset();
        self.ctrl_d_exit_press.reset();
    }

    fn apply_normal_key(&mut self, event: &KeyEvent) -> Result<PromptInputActionV2, TuiError> {
        if self.pending_replace {
            self.pending_replace = false;
            let count = self.take_count();
            if let KeyCode::Char(ch) = event.code {
                let replacement = ch.to_string();
                self.replace_chars_under_cursor(&replacement, count);
                self.record_vim_change(RecordedVimChange::Replace { replacement, count });
                return Ok(PromptInputActionV2::Changed);
            }
            return Ok(PromptInputActionV2::Ignored);
        }

        if let Some(find) = self.pending_find_motion.take() {
            let count = self.take_count();
            if let KeyCode::Char(ch) = event.code {
                self.apply_find_motion(find, &ch.to_string(), count, true);
                return Ok(PromptInputActionV2::Changed);
            }
            return Ok(PromptInputActionV2::Ignored);
        }

        if self.pending_g_motion {
            self.pending_g_motion = false;
            return match event.code {
                KeyCode::Char('g') => {
                    let count = self.take_count();
                    self.input.cursor = if count > 1 {
                        start_of_logical_line_number_cursor(&self.input.text, count)
                    } else {
                        0
                    };
                    Ok(PromptInputActionV2::Changed)
                }
                _ => {
                    self.pending_count = None;
                    Ok(PromptInputActionV2::Ignored)
                }
            };
        }

        if self.pending_operator_g_motion {
            self.pending_operator_g_motion = false;
            let Some(operator) = self.pending_operator.take() else {
                self.pending_count = None;
                self.pending_operator_motion_count = None;
                return Ok(PromptInputActionV2::Ignored);
            };
            let count = self.take_operator_effective_count();
            return match event.code {
                KeyCode::Char('g') => {
                    self.execute_operator_motion(operator, "gg", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "gg".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('j') => {
                    self.execute_operator_motion(operator, "gj", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "gj".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('k') => {
                    self.execute_operator_motion(operator, "gk", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "gk".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                _ => {
                    self.pending_count = None;
                    self.pending_operator_motion_count = None;
                    Ok(PromptInputActionV2::Ignored)
                }
            };
        }

        if let Some(find) = self.pending_operator_find_motion.take() {
            let Some(operator) = self.pending_operator.take() else {
                self.pending_count = None;
                self.pending_operator_motion_count = None;
                return Ok(PromptInputActionV2::Ignored);
            };
            let count = self.take_operator_effective_count();
            if let KeyCode::Char(ch) = event.code {
                let target = ch.to_string();
                self.execute_operator_find(operator, find, &target, count);
                self.record_vim_change(RecordedVimChange::OperatorFind {
                    op: operator,
                    find,
                    target,
                    count,
                });
                return Ok(PromptInputActionV2::Changed);
            }
            self.pending_count = None;
            self.pending_operator_motion_count = None;
            return Ok(PromptInputActionV2::Ignored);
        }

        if let Some(is_inner) = self.pending_operator_text_object_inner.take() {
            let Some(operator) = self.pending_operator.take() else {
                self.pending_count = None;
                self.pending_operator_motion_count = None;
                return Ok(PromptInputActionV2::Ignored);
            };
            let count = self.take_operator_effective_count();
            if let KeyCode::Char(ch) = event.code
                && is_text_object_type_char(ch)
            {
                self.execute_operator_text_object(operator, is_inner, ch, count);
                self.record_vim_change(RecordedVimChange::OperatorTextObject {
                    op: operator,
                    is_inner,
                    object_type: ch,
                    count,
                });
                return Ok(PromptInputActionV2::Changed);
            }
            self.pending_count = None;
            self.pending_operator_motion_count = None;
            return Ok(PromptInputActionV2::Ignored);
        }

        if let Some(indent_dir) = self.pending_indent_dir.take() {
            let count = self.take_count();
            return match event.code {
                KeyCode::Char(ch) if ch == indent_dir => {
                    self.execute_indent(indent_dir, count);
                    self.record_vim_change(RecordedVimChange::Indent {
                        dir: indent_dir,
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                _ => {
                    self.pending_count = None;
                    Ok(PromptInputActionV2::Ignored)
                }
            };
        }

        if let Some(operator) = self.pending_operator.take() {
            if let KeyCode::Char(ch) = event.code
                && ch.is_ascii_digit()
            {
                let digit = ch.to_digit(10).unwrap_or(0) as usize;
                let next = self
                    .pending_operator_motion_count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(MAX_VIM_COUNT);
                self.pending_operator_motion_count = Some(next);
                self.pending_operator = Some(operator);
                return Ok(PromptInputActionV2::Changed);
            }

            let count = self.take_operator_effective_count();
            return match event.code {
                KeyCode::Backspace => {
                    self.execute_operator_motion(operator, "h", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "h".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Delete => {
                    self.pending_count = None;
                    self.pending_operator_motion_count = None;
                    Ok(PromptInputActionV2::Ignored)
                }
                KeyCode::Left => {
                    self.execute_operator_motion(operator, "h", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "h".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Right => {
                    self.execute_operator_motion(operator, "l", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "l".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Up => {
                    self.execute_operator_motion(operator, "k", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "k".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Down => {
                    self.execute_operator_motion(operator, "j", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "j".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char(ch) if ch == operator.trigger_char() => {
                    self.execute_line_operator(operator, count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: operator.trigger_char().to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('G') => {
                    self.execute_operator_motion(operator, "G", count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion: "G".to_string(),
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('g') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_g_motion = true;
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('f') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_find_motion = Some(FindMotion::ForwardTo);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('F') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_find_motion = Some(FindMotion::BackwardTo);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('t') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_find_motion = Some(FindMotion::ForwardTill);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('T') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_find_motion = Some(FindMotion::BackwardTill);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('i') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_text_object_inner = Some(true);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char('a') => {
                    self.pending_operator = Some(operator);
                    self.pending_count = Some(count);
                    self.pending_operator_text_object_inner = Some(false);
                    Ok(PromptInputActionV2::Changed)
                }
                KeyCode::Char(ch) if is_simple_operator_motion_char(ch) => {
                    let motion = ch.to_string();
                    self.execute_operator_motion(operator, &motion, count);
                    self.record_vim_change(RecordedVimChange::Operator {
                        op: operator,
                        motion,
                        count,
                    });
                    Ok(PromptInputActionV2::Changed)
                }
                _ => {
                    self.pending_count = None;
                    self.pending_operator_motion_count = None;
                    Ok(PromptInputActionV2::Ignored)
                }
            };
        }

        if let KeyCode::Char(ch) = event.code
            && ch.is_ascii_digit()
            && (ch != '0' || self.pending_count.is_some())
        {
            let digit = ch.to_digit(10).unwrap_or(0) as usize;
            let next = self
                .pending_count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit)
                .min(MAX_VIM_COUNT);
            self.pending_count = Some(next);
            return Ok(PromptInputActionV2::Changed);
        }

        let had_pending_count = self.pending_count.is_some();
        let count = self.take_count();

        match event.code {
            KeyCode::Left if !had_pending_count => {
                self.input.apply_key_with_columns(
                    &KeyEvent::plain(KeyCode::Left),
                    Some(self.input_columns),
                );
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Right if !had_pending_count => {
                self.input.apply_key_with_columns(
                    &KeyEvent::plain(KeyCode::Right),
                    Some(self.input_columns),
                );
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Up if !had_pending_count => {
                if !(self.input.multiline && self.input.move_up_visual_line(self.input_columns)) {
                    self.history_prev();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Down if !had_pending_count => {
                if !(self.input.multiline && self.input.move_down_visual_line(self.input_columns)) {
                    self.history_next();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Left => {
                for _ in 0..count {
                    self.input.apply_key_with_columns(
                        &KeyEvent::plain(KeyCode::Left),
                        Some(self.input_columns),
                    );
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Right => {
                for _ in 0..count {
                    self.input.apply_key_with_columns(
                        &KeyEvent::plain(KeyCode::Right),
                        Some(self.input_columns),
                    );
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Up => {
                for _ in 0..count {
                    if !self.input.move_up_logical_line() {
                        self.input.cursor = 0;
                        break;
                    }
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Down => {
                for _ in 0..count {
                    if !self.input.move_down_logical_line() {
                        self.input.cursor = self.input.text.chars().count();
                        break;
                    }
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Backspace => {
                for _ in 0..count {
                    self.input.apply_key_with_columns(
                        &KeyEvent::plain(KeyCode::Left),
                        Some(self.input_columns),
                    );
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Delete => {
                if !had_pending_count {
                    for _ in 0..count {
                        self.delete_grapheme_under_cursor();
                    }
                    self.record_vim_change(RecordedVimChange::DeleteGrapheme { count });
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('i') => {
                self.enter_insert_mode();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('I') => {
                self.input.cursor =
                    first_non_blank_logical_line_cursor(&self.input.text, self.input.cursor);
                self.enter_insert_mode();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('a') => {
                self.input.cursor = (self.input.cursor + 1).min(self.input.text.chars().count());
                self.enter_insert_mode();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('A') => {
                self.input.cursor = logical_line_end_cursor(&self.input.text, self.input.cursor);
                self.enter_insert_mode();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('o') => {
                self.open_logical_line(true);
                self.record_vim_change(RecordedVimChange::OpenLine { below: true });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('O') => {
                self.open_logical_line(false);
                self.record_vim_change(RecordedVimChange::OpenLine { below: false });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('h') => {
                for _ in 0..count {
                    self.input.apply_key_with_columns(
                        &KeyEvent::plain(KeyCode::Left),
                        Some(self.input_columns),
                    );
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('l') => {
                for _ in 0..count {
                    self.input.apply_key_with_columns(
                        &KeyEvent::plain(KeyCode::Right),
                        Some(self.input_columns),
                    );
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('w') => {
                for _ in 0..count {
                    self.move_word_forward();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('b') => {
                for _ in 0..count {
                    self.move_word_backward();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('e') => {
                for _ in 0..count {
                    self.move_word_end();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('W') => {
                for _ in 0..count {
                    self.move_big_word_forward();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('B') => {
                for _ in 0..count {
                    self.move_big_word_backward();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('E') => {
                for _ in 0..count {
                    self.move_big_word_end();
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('0') => {
                self.input.cursor = logical_line_start_cursor(&self.input.text, self.input.cursor);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('^') => {
                self.input.cursor =
                    first_non_blank_logical_line_cursor(&self.input.text, self.input.cursor);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('$') => {
                self.input.cursor = logical_line_end_cursor(&self.input.text, self.input.cursor);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('j') => {
                for _ in 0..count {
                    if !self.input.move_down_logical_line() {
                        self.input.cursor = self.input.text.chars().count();
                        break;
                    }
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('k') => {
                for _ in 0..count {
                    if !self.input.move_up_logical_line() {
                        self.input.cursor = 0;
                        break;
                    }
                }
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('g') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_g_motion = true;
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('G') => {
                self.input.cursor = if count > 1 {
                    start_of_logical_line_number_cursor(&self.input.text, count)
                } else {
                    start_of_last_logical_line_cursor(&self.input.text)
                };
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('f') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_find_motion = Some(FindMotion::ForwardTo);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('F') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_find_motion = Some(FindMotion::BackwardTo);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('t') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_find_motion = Some(FindMotion::ForwardTill);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('T') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_find_motion = Some(FindMotion::BackwardTill);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char(';') => {
                self.repeat_find_motion(false, count);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char(',') => {
                self.repeat_find_motion(true, count);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('r') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_replace = true;
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('~') => {
                for _ in 0..count {
                    self.toggle_case_under_cursor();
                }
                self.record_vim_change(RecordedVimChange::ToggleCase { count });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('J') => {
                self.join_next_logical_lines(count);
                self.record_vim_change(RecordedVimChange::Join { count });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('.') => {
                self.replay_last_vim_change();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('u') if !event.modifiers.ctrl => {
                self.undo_prompt_edit();
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('p') => {
                self.execute_paste_register(true, count);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('P') => {
                self.execute_paste_register(false, count);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('>') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_indent_dir = Some('>');
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('<') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_indent_dir = Some('<');
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('D') => {
                self.execute_operator_motion(VimOperator::Delete, "$", 1);
                self.record_vim_change(RecordedVimChange::Operator {
                    op: VimOperator::Delete,
                    motion: "$".to_string(),
                    count: 1,
                });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('C') => {
                self.execute_operator_motion(VimOperator::Change, "$", 1);
                self.record_vim_change(RecordedVimChange::Operator {
                    op: VimOperator::Change,
                    motion: "$".to_string(),
                    count: 1,
                });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('d') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_operator = Some(VimOperator::Delete);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('c') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_operator = Some(VimOperator::Change);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('y') => {
                if count > 1 {
                    self.pending_count = Some(count);
                }
                self.pending_operator = Some(VimOperator::Yank);
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('Y') => {
                self.execute_line_operator(VimOperator::Yank, count);
                self.record_vim_change(RecordedVimChange::Operator {
                    op: VimOperator::Yank,
                    motion: "y".to_string(),
                    count,
                });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('x') => {
                for _ in 0..count {
                    self.delete_grapheme_under_cursor();
                }
                self.record_vim_change(RecordedVimChange::DeleteGrapheme { count });
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Char('u') if event.modifiers.ctrl => {
                self.input.set_text("");
                Ok(PromptInputActionV2::Changed)
            }
            _ => Ok(PromptInputActionV2::Ignored),
        }
    }

    fn apply_command_key(&mut self, event: &KeyEvent) -> Result<PromptInputActionV2, TuiError> {
        match event.code {
            KeyCode::Escape => {
                self.enter_insert_mode();
                self.input.set_text("");
                Ok(PromptInputActionV2::Changed)
            }
            KeyCode::Enter => {
                let cmd = self.input.text.clone();
                self.input.set_text("");
                self.enter_insert_mode();
                Ok(PromptInputActionV2::Command(cmd))
            }
            _ => {
                let action = self
                    .input
                    .apply_key_with_columns(event, Some(self.input_columns));
                match action {
                    TextInputAction::Changed => Ok(PromptInputActionV2::Changed),
                    _ => Ok(PromptInputActionV2::Ignored),
                }
            }
        }
    }

    fn apply_completion_key(&mut self, event: &KeyEvent) -> PromptInputActionV2 {
        match event.code {
            KeyCode::Escape => {
                self.completion_index = None;
                self.completion_scroll_offset = 0;
                PromptInputActionV2::Changed
            }
            KeyCode::Up | KeyCode::Left => {
                if let Some(idx) = self.completion_index {
                    self.set_completion_index(idx.saturating_sub(1));
                }
                PromptInputActionV2::Changed
            }
            KeyCode::Down | KeyCode::Right => {
                if let Some(idx) = self.completion_index {
                    let max = self.completions.len().saturating_sub(1);
                    self.set_completion_index((idx + 1).min(max));
                }
                PromptInputActionV2::Changed
            }
            KeyCode::Enter => {
                if let Some(idx) = self.completion_index
                    && let Some(item) = self.completions.get(idx)
                {
                    if item.value.trim_start().starts_with('/') {
                        let cmd = item.value.clone();
                        self.input.set_text("");
                        self.completion_index = None;
                        self.completion_scroll_offset = 0;
                        self.enter_insert_mode();
                        return PromptInputActionV2::Command(cmd);
                    }
                    self.input.set_text(item.value.clone());
                }
                self.completion_index = None;
                self.completion_scroll_offset = 0;
                PromptInputActionV2::Changed
            }
            KeyCode::Tab => {
                if let Some(idx) = self.completion_index
                    && let Some(item) = self.completions.get(idx)
                {
                    self.input.set_text(if item.value.starts_with('/') {
                        format!("{} ", item.value.trim_end())
                    } else {
                        item.value.clone()
                    });
                }
                self.completion_index = None;
                self.completion_scroll_offset = 0;
                PromptInputActionV2::Changed
            }
            _ => PromptInputActionV2::Ignored,
        }
    }

    fn trigger_completion(&mut self) {
        if !self.completions.is_empty() {
            self.set_completion_index(0);
        }
    }

    fn set_completion_index(&mut self, index: usize) {
        if self.completions.is_empty() {
            self.completion_index = None;
            self.completion_scroll_offset = 0;
            return;
        }
        let max = self.completions.len().saturating_sub(1);
        let index = index.min(max);
        self.completion_index = Some(index);
        if index < self.completion_scroll_offset {
            self.completion_scroll_offset = index;
        } else if index >= self.completion_scroll_offset + MAX_VISIBLE_COMPLETIONS {
            self.completion_scroll_offset = index + 1 - MAX_VISIBLE_COMPLETIONS;
        }
    }

    fn insert_text_at_cursor(&mut self, text: &str) {
        for ch in text.chars() {
            let event = KeyEvent::char(ch);
            let _ = self
                .input
                .apply_key_with_columns(&event, Some(self.input_columns));
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = self
            .history_index
            .unwrap_or(self.history.len())
            .saturating_sub(1);
        self.history_index = Some(index);
        self.input = TextInputState::with_text(self.history[index].clone(), self.input.multiline);
    }

    fn history_next(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };
        if index + 1 >= self.history.len() {
            self.history_index = None;
            self.input = TextInputState::new(self.input.multiline);
        } else {
            self.history_index = Some(index + 1);
            self.input =
                TextInputState::with_text(self.history[index + 1].clone(), self.input.multiline);
        }
    }

    fn move_word_forward(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        let mut i = self.input.cursor;

        if let Some(current) = text.get(i).copied() {
            if is_vim_word_char(current) {
                while i < text.len() && is_vim_word_char(text[i]) {
                    i += 1;
                }
            } else if is_vim_punctuation(current) {
                while i < text.len() && is_vim_punctuation(text[i]) {
                    i += 1;
                }
            }
        }

        while i < text.len() && is_vim_whitespace(text[i]) {
            i += 1;
        }
        self.input.cursor = i;
    }

    fn move_word_backward(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        let mut i = self.input.cursor;

        while i > 0 && is_vim_whitespace(text[i - 1]) {
            i -= 1;
        }

        if i == 0 {
            self.input.cursor = 0;
            return;
        }

        if is_vim_word_char(text[i - 1]) {
            while i > 0 && is_vim_word_char(text[i - 1]) {
                i -= 1;
            }
        } else if is_vim_punctuation(text[i - 1]) {
            while i > 0 && is_vim_punctuation(text[i - 1]) {
                i -= 1;
            }
        }
        self.input.cursor = i;
    }

    fn move_word_end(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        let mut i = self.input.cursor;
        if i >= text.len() {
            return;
        }

        i += 1;
        while i < text.len() && is_vim_whitespace(text[i]) {
            i += 1;
        }
        if i >= text.len() {
            self.input.cursor = text.len();
            return;
        }

        if is_vim_word_char(text[i]) {
            while i + 1 < text.len() && is_vim_word_char(text[i + 1]) {
                i += 1;
            }
        } else if is_vim_punctuation(text[i]) {
            while i + 1 < text.len() && is_vim_punctuation(text[i + 1]) {
                i += 1;
            }
        }
        self.input.cursor = i;
    }

    fn move_big_word_forward(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        let mut i = self.input.cursor;

        while i < text.len() && !is_vim_whitespace(text[i]) {
            i += 1;
        }
        while i < text.len() && is_vim_whitespace(text[i]) {
            i += 1;
        }
        self.input.cursor = i;
    }

    fn move_big_word_backward(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        if text.is_empty() {
            self.input.cursor = 0;
            return;
        }

        let mut i = self.input.cursor.min(text.len().saturating_sub(1));

        if i > 0 && is_vim_whitespace(text[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_vim_whitespace(text[i]) {
            i -= 1;
        }
        if i < text.len() && !is_vim_whitespace(text[i]) {
            while i > 0 && !is_vim_whitespace(text[i - 1]) {
                i -= 1;
            }
        }
        self.input.cursor = i;
    }

    fn move_big_word_end(&mut self) {
        let text: Vec<char> = self.input.text.chars().collect();
        let mut i = self.input.cursor;
        if i >= text.len() {
            return;
        }

        let at_end_of_word =
            !is_vim_whitespace(text[i]) && (i + 1 >= text.len() || is_vim_whitespace(text[i + 1]));
        if at_end_of_word {
            i += 1;
            while i < text.len() && is_vim_whitespace(text[i]) {
                i += 1;
            }
        }
        if i >= text.len() {
            self.input.cursor = text.len();
            return;
        }
        if is_vim_whitespace(text[i]) {
            while i < text.len() && is_vim_whitespace(text[i]) {
                i += 1;
            }
        }
        if i >= text.len() {
            self.input.cursor = text.len();
            return;
        }

        while i + 1 < text.len() && !is_vim_whitespace(text[i + 1]) {
            i += 1;
        }
        self.input.cursor = i;
    }

    fn take_count(&mut self) -> usize {
        self.pending_count.take().unwrap_or(1).max(1)
    }

    fn take_operator_effective_count(&mut self) -> usize {
        let operator_count = self.pending_count.take().unwrap_or(1).max(1);
        let motion_count = self
            .pending_operator_motion_count
            .take()
            .unwrap_or(1)
            .max(1);
        operator_count
            .saturating_mul(motion_count)
            .min(MAX_VIM_COUNT)
    }

    fn apply_find_motion(&mut self, find: FindMotion, target: &str, count: usize, record: bool) {
        if let Some(cursor) =
            find_character(&self.input.text, self.input.cursor, target, find, count)
        {
            self.input.cursor = cursor;
            if record {
                self.last_find_motion = Some((find, target.to_string()));
            }
        }
    }

    fn repeat_find_motion(&mut self, reverse: bool, count: usize) {
        let Some((find, target)) = self.last_find_motion.clone() else {
            return;
        };
        let effective_find = if reverse { find.reversed() } else { find };
        self.apply_find_motion(effective_find, &target, count, false);
    }

    fn enter_insert_mode(&mut self) {
        self.mode = InputMode::Insert;
        self.vim_inserted_text.clear();
    }

    fn switch_to_normal_mode_from_insert(&mut self) {
        if !self.vim_inserted_text.is_empty() {
            self.record_vim_change(RecordedVimChange::Insert {
                text: self.vim_inserted_text.clone(),
            });
        }
        if self.input.cursor > 0 {
            let chars: Vec<char> = self.input.text.chars().collect();
            if chars.get(self.input.cursor.saturating_sub(1)) != Some(&'\n') {
                self.input.cursor = prev_grapheme_start(&self.input.text, self.input.cursor)
                    .unwrap_or_else(|| self.input.cursor.saturating_sub(1));
            }
        }
        self.vim_inserted_text.clear();
        self.mode = InputMode::Normal;
    }

    fn record_vim_change(&mut self, change: RecordedVimChange) {
        if !self.replaying_vim_change {
            self.last_vim_change = Some(change);
        }
    }

    fn undo_entry(&self) -> PromptUndoEntry {
        PromptUndoEntry {
            text: self.input.text.clone(),
            cursor: self.input.cursor,
            pasted_texts: self.pasted_texts.clone(),
            pasted_images: self.pasted_images.clone(),
            next_paste_id: self.next_paste_id,
            pending_space_after_image: self.pending_space_after_image,
        }
    }

    fn record_undo_if_content_changed(
        &mut self,
        before: PromptUndoEntry,
        action: &PromptInputActionV2,
    ) {
        if matches!(action, PromptInputActionV2::Ignored) || self.skip_next_undo_snapshot {
            self.skip_next_undo_snapshot = false;
            return;
        }
        self.push_undo_if_changed(before);
    }

    fn push_undo_if_changed(&mut self, before: PromptUndoEntry) {
        let after = self.undo_entry();
        if !prompt_undo_content_changed(&before, &after) {
            return;
        }
        if self
            .undo_stack
            .last()
            .is_some_and(|last| last.text == before.text)
        {
            return;
        }
        self.undo_stack.push(before);
        if self.undo_stack.len() > MAX_PROMPT_UNDO_SIZE {
            let overflow = self.undo_stack.len() - MAX_PROMPT_UNDO_SIZE;
            self.undo_stack.drain(..overflow);
        }
    }

    fn undo_prompt_edit(&mut self) {
        let Some(previous) = self.undo_stack.pop() else {
            return;
        };
        self.input
            .set_text_and_cursor(previous.text, previous.cursor);
        self.pasted_texts = previous.pasted_texts;
        self.pasted_images = previous.pasted_images;
        self.next_paste_id = previous.next_paste_id;
        self.pending_space_after_image = previous.pending_space_after_image;
        self.clear_pending_vim_state();
        self.skip_next_undo_snapshot = true;
    }

    fn clear_undo_stack(&mut self) {
        self.undo_stack.clear();
    }

    fn clear_pending_vim_state(&mut self) {
        self.pending_g_motion = false;
        self.pending_find_motion = None;
        self.pending_replace = false;
        self.pending_count = None;
        self.pending_operator = None;
        self.pending_operator_motion_count = None;
        self.pending_operator_g_motion = false;
        self.pending_operator_find_motion = None;
        self.pending_operator_text_object_inner = None;
        self.pending_indent_dir = None;
        self.vim_inserted_text.clear();
    }

    fn replay_last_vim_change(&mut self) {
        let Some(change) = self.last_vim_change.clone() else {
            return;
        };
        self.replaying_vim_change = true;
        match change {
            RecordedVimChange::Insert { text } => {
                self.insert_text_at_cursor(&text);
            }
            RecordedVimChange::Operator { op, motion, count } => {
                if motion == op.trigger_char().to_string() {
                    self.execute_line_operator(op, count);
                } else {
                    self.execute_operator_motion(op, &motion, count);
                }
            }
            RecordedVimChange::OperatorFind {
                op,
                find,
                target,
                count,
            } => {
                self.execute_operator_find(op, find, &target, count);
            }
            RecordedVimChange::OperatorTextObject {
                op,
                is_inner,
                object_type,
                count,
            } => {
                self.execute_operator_text_object(op, is_inner, object_type, count);
            }
            RecordedVimChange::Replace { replacement, count } => {
                self.replace_chars_under_cursor(&replacement, count);
            }
            RecordedVimChange::DeleteGrapheme { count } => {
                for _ in 0..count {
                    self.delete_grapheme_under_cursor();
                }
            }
            RecordedVimChange::ToggleCase { count } => {
                for _ in 0..count {
                    self.toggle_case_under_cursor();
                }
            }
            RecordedVimChange::Indent { dir, count } => {
                self.execute_indent(dir, count);
            }
            RecordedVimChange::Join { count } => {
                self.join_next_logical_lines(count);
            }
            RecordedVimChange::OpenLine { below } => {
                self.open_logical_line(below);
            }
        }
        self.replaying_vim_change = false;
    }

    fn delete_grapheme_under_cursor(&mut self) {
        let Some((start, end, _)) = grapheme_range_at_or_after(&self.input.text, self.input.cursor)
        else {
            return;
        };
        let deleted_len = end.saturating_sub(start).max(1);
        let new_text = replace_char_range_owned(&self.input.text, start, end, "");
        let max_cursor = new_text.chars().count().saturating_sub(1);
        self.input
            .set_text_and_cursor(new_text, start.min(max_cursor));
        let _ = deleted_len;
    }

    fn replace_chars_under_cursor(&mut self, replacement: &str, count: usize) {
        let ranges = grapheme_ranges(&self.input.text);
        let Some((start, _, _)) = ranges
            .iter()
            .find(|(start, end, _)| *start >= self.input.cursor || *end > self.input.cursor)
            .copied()
        else {
            return;
        };
        let mut end = start;
        let mut replaced = 0usize;
        for (range_start, range_end, _) in ranges {
            if range_start < start {
                continue;
            }
            if replaced >= count.max(1) {
                break;
            }
            end = range_end;
            replaced += 1;
        }
        let repeated = replacement.repeat(replaced);
        let new_text = replace_char_range_owned(&self.input.text, start, end, &repeated);
        let cursor = start + repeated.chars().count().saturating_sub(1);
        self.input.set_text_and_cursor(new_text, cursor);
    }

    fn toggle_case_under_cursor(&mut self) {
        let Some((start, end, grapheme)) =
            grapheme_range_at_or_after(&self.input.text, self.input.cursor)
        else {
            return;
        };
        let toggled = if grapheme == grapheme.to_uppercase() {
            grapheme.to_lowercase()
        } else {
            grapheme.to_uppercase()
        };
        let new_text = replace_char_range_owned(&self.input.text, start, end, &toggled);
        self.input
            .set_text_and_cursor(new_text, start + toggled.chars().count());
    }

    fn join_next_logical_lines(&mut self, count: usize) {
        let mut text = self.input.text.clone();
        let mut cursor = self.input.cursor;
        let mut final_cursor = cursor;
        for _ in 0..count.max(1) {
            let Some((new_text, new_cursor)) = join_next_logical_line_once(&text, cursor) else {
                break;
            };
            text = new_text;
            cursor = new_cursor;
            final_cursor = new_cursor;
        }
        self.input.set_text_and_cursor(text, final_cursor);
    }

    fn open_logical_line(&mut self, below: bool) {
        let lines: Vec<&str> = self.input.text.split('\n').collect();
        let current_line = logical_line_index_at_cursor(&self.input.text, self.input.cursor);
        let insert_line = if below {
            current_line + 1
        } else {
            current_line
        }
        .min(lines.len());

        let mut new_lines = Vec::with_capacity(lines.len() + 1);
        new_lines.extend_from_slice(&lines[..insert_line]);
        new_lines.push("");
        new_lines.extend_from_slice(&lines[insert_line..]);

        let cursor = line_start_offset_from_lines(&new_lines, insert_line);
        self.input.set_text_and_cursor(new_lines.join("\n"), cursor);
        self.enter_insert_mode();
    }

    fn execute_indent(&mut self, dir: char, count: usize) {
        let current_line = logical_line_index_at_cursor(&self.input.text, self.input.cursor);
        let mut lines: Vec<String> = self.input.text.split('\n').map(str::to_string).collect();
        let lines_to_affect = count.max(1).min(lines.len().saturating_sub(current_line));

        for offset in 0..lines_to_affect {
            let line_index = current_line + offset;
            let Some(line) = lines.get_mut(line_index) else {
                continue;
            };
            if dir == '>' {
                line.insert_str(0, "  ");
            } else if line.starts_with("  ") {
                line.drain(..2);
            } else if line.starts_with('\t') {
                line.drain(..1);
            } else {
                let remove_chars = line
                    .chars()
                    .take_while(|ch| ch.is_whitespace())
                    .take(2)
                    .count();
                if remove_chars > 0 {
                    let byte_end = char_to_byte_index(line, remove_chars);
                    line.drain(..byte_end);
                }
            }
        }

        let first_non_blank = lines
            .get(current_line)
            .map(|line| line.chars().take_while(|ch| ch.is_whitespace()).count())
            .unwrap_or(0);
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let cursor = line_start_offset_from_lines(&line_refs, current_line) + first_non_blank;
        self.input.set_text_and_cursor(lines.join("\n"), cursor);
    }

    fn execute_operator_motion(&mut self, operator: VimOperator, motion: &str, count: usize) {
        let Some(target) =
            resolve_operator_motion_cursor(&self.input.text, self.input.cursor, motion, count)
        else {
            return;
        };
        if target == self.input.cursor {
            return;
        }
        let Some((from, to, linewise)) = operator_range(
            &self.input.text,
            self.input.cursor,
            target,
            motion,
            operator,
            count,
        ) else {
            return;
        };
        self.apply_operator_range(operator, from, to, linewise);
    }

    fn execute_operator_find(
        &mut self,
        operator: VimOperator,
        find: FindMotion,
        target: &str,
        count: usize,
    ) {
        let Some(target_cursor) =
            find_character(&self.input.text, self.input.cursor, target, find, count)
        else {
            return;
        };
        let from = self.input.cursor.min(target_cursor);
        let max_offset = self.input.cursor.max(target_cursor);
        let to = next_grapheme_end(&self.input.text, max_offset).unwrap_or(max_offset);
        self.apply_operator_range(operator, from, to, false);
        self.last_find_motion = Some((find, target.to_string()));
    }

    fn execute_operator_text_object(
        &mut self,
        operator: VimOperator,
        is_inner: bool,
        object_type: char,
        _count: usize,
    ) {
        let Some((from, to)) =
            find_text_object_range(&self.input.text, self.input.cursor, object_type, is_inner)
        else {
            return;
        };
        self.apply_operator_range(operator, from, to, false);
    }

    fn apply_operator_range(
        &mut self,
        operator: VimOperator,
        from: usize,
        to: usize,
        linewise: bool,
    ) {
        let text_len = self.input.text.chars().count();
        let from = from.min(text_len);
        let to = to.min(text_len);
        if from >= to {
            return;
        }

        let mut content: String = self.input.text.chars().skip(from).take(to - from).collect();
        if linewise && !content.ends_with('\n') {
            content.push('\n');
        }
        self.vim_register = content;
        self.vim_register_linewise = linewise;

        match operator {
            VimOperator::Yank => {
                self.input.cursor = from;
            }
            VimOperator::Delete => {
                let new_text = replace_char_range_owned(&self.input.text, from, to, "");
                let max_cursor = last_editable_cursor(&new_text);
                self.input
                    .set_text_and_cursor(new_text, from.min(max_cursor));
            }
            VimOperator::Change => {
                let new_text = replace_char_range_owned(&self.input.text, from, to, "");
                self.input.set_text_and_cursor(new_text, from);
                self.enter_insert_mode();
            }
        }
    }

    fn execute_paste_register(&mut self, after: bool, count: usize) {
        if self.vim_register.is_empty() {
            return;
        }

        let count = count.max(1);
        let is_linewise = self.vim_register_linewise || self.vim_register.ends_with('\n');
        if is_linewise {
            let content = self
                .vim_register
                .strip_suffix('\n')
                .unwrap_or(&self.vim_register);
            let content_lines: Vec<&str> = content.split('\n').collect();
            let mut repeated_lines = Vec::with_capacity(content_lines.len() * count);
            for _ in 0..count {
                repeated_lines.extend(content_lines.iter().copied());
            }

            let lines: Vec<&str> = self.input.text.split('\n').collect();
            let current_line = logical_line_index_at_cursor(&self.input.text, self.input.cursor);
            let insert_line = if after {
                current_line + 1
            } else {
                current_line
            }
            .min(lines.len());

            let mut new_lines = Vec::with_capacity(lines.len() + repeated_lines.len());
            new_lines.extend_from_slice(&lines[..insert_line]);
            new_lines.extend(repeated_lines);
            new_lines.extend_from_slice(&lines[insert_line..]);

            let cursor = line_start_offset_from_lines(&new_lines, insert_line);
            self.input.set_text_and_cursor(new_lines.join("\n"), cursor);
        } else {
            let text_to_insert = self.vim_register.repeat(count);
            let text_len = self.input.text.chars().count();
            let insert_point = if after && self.input.cursor < text_len {
                grapheme_range_at_or_after(&self.input.text, self.input.cursor)
                    .map(|(_, end, _)| end)
                    .unwrap_or(self.input.cursor)
            } else {
                self.input.cursor
            };
            let new_text = replace_char_range_owned(
                &self.input.text,
                insert_point,
                insert_point,
                &text_to_insert,
            );
            let last_grapheme_len = text_to_insert
                .graphemes(true)
                .next_back()
                .map(|grapheme| grapheme.chars().count())
                .unwrap_or(1);
            let new_offset = insert_point
                + text_to_insert
                    .chars()
                    .count()
                    .saturating_sub(last_grapheme_len);
            self.input
                .set_text_and_cursor(new_text, insert_point.max(new_offset));
        }
    }

    fn execute_line_operator(&mut self, operator: VimOperator, count: usize) {
        let text = self.input.text.clone();
        let range = logical_line_range_for_count(&text, self.input.cursor, count);
        let Some((line_start, line_end, current_line, lines_to_affect)) = range else {
            return;
        };

        let mut content: String = text
            .chars()
            .skip(line_start)
            .take(line_end.saturating_sub(line_start))
            .collect();
        if !content.ends_with('\n') {
            content.push('\n');
        }
        self.vim_register = content;
        self.vim_register_linewise = true;

        match operator {
            VimOperator::Yank => {
                self.input.cursor = line_start;
            }
            VimOperator::Delete => {
                let chars: Vec<char> = text.chars().collect();
                let mut delete_start = line_start;
                let delete_end = line_end;
                if delete_end == chars.len()
                    && delete_start > 0
                    && chars.get(delete_start - 1) == Some(&'\n')
                {
                    delete_start -= 1;
                }
                let new_text = replace_char_range_owned(&text, delete_start, delete_end, "");
                let max_cursor = last_editable_cursor(&new_text);
                self.input
                    .set_text_and_cursor(new_text, delete_start.min(max_cursor));
            }
            VimOperator::Change => {
                let line_count = logical_line_count(&text);
                if line_count == 1 {
                    self.input.set_text("");
                    self.enter_insert_mode();
                } else {
                    let lines: Vec<&str> = text.split('\n').collect();
                    let mut new_lines = Vec::with_capacity(lines.len() - lines_to_affect + 1);
                    new_lines.extend_from_slice(&lines[..current_line]);
                    new_lines.push("");
                    new_lines.extend_from_slice(&lines[current_line + lines_to_affect..]);
                    let new_text = new_lines.join("\n");
                    self.input.set_text_and_cursor(new_text, line_start);
                    self.enter_insert_mode();
                }
            }
        }
    }
}

fn join_next_logical_line_once(text: &str, cursor: usize) -> Option<(String, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let current_start = logical_line_start_cursor(text, cursor);
    let current_end = logical_line_end_cursor(text, cursor);
    if current_end >= chars.len() {
        return None;
    }

    let next_start = current_end + 1;
    let next_end = logical_line_end_cursor(text, next_start);
    let current_line: String = chars[current_start..current_end].iter().collect();
    let next_line_raw: String = chars[next_start..next_end].iter().collect();
    let next_line = next_line_raw.trim_start();

    let mut joined = current_line.clone();
    if !next_line.is_empty() {
        if !joined.ends_with(' ') && !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(next_line);
    }

    let replacement_end = next_end;
    let new_text = replace_char_range_owned(text, current_start, replacement_end, &joined);
    Some((new_text, current_start + current_line.chars().count()))
}

fn resolve_operator_motion_cursor(
    text: &str,
    cursor: usize,
    motion: &str,
    count: usize,
) -> Option<usize> {
    let count = count.max(1);
    let mut cursor = cursor.min(text.chars().count());
    match motion {
        "h" => {
            for _ in 0..count {
                cursor = cursor.saturating_sub(1);
            }
            Some(cursor)
        }
        "l" => {
            let len = text.chars().count();
            for _ in 0..count {
                cursor = (cursor + 1).min(len);
            }
            Some(cursor)
        }
        "j" | "gj" => Some(resolve_logical_line_delta_cursor(
            text,
            cursor,
            count as isize,
        )),
        "k" | "gk" => Some(resolve_logical_line_delta_cursor(
            text,
            cursor,
            -(count as isize),
        )),
        "w" => {
            for _ in 0..count {
                cursor = next_vim_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "b" => {
            for _ in 0..count {
                cursor = prev_vim_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "e" => {
            for _ in 0..count {
                cursor = end_of_vim_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "W" => {
            for _ in 0..count {
                cursor = next_big_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "B" => {
            for _ in 0..count {
                cursor = prev_big_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "E" => {
            for _ in 0..count {
                cursor = end_of_big_word_cursor(text, cursor);
            }
            Some(cursor)
        }
        "0" => Some(logical_line_start_cursor(text, cursor)),
        "^" => Some(first_non_blank_logical_line_cursor(text, cursor)),
        "$" => Some(logical_line_end_cursor(text, cursor)),
        "G" => Some(if count > 1 {
            start_of_logical_line_number_cursor(text, count)
        } else {
            start_of_last_logical_line_cursor(text)
        }),
        "gg" => Some(if count > 1 {
            start_of_logical_line_number_cursor(text, count)
        } else {
            0
        }),
        _ => None,
    }
}

fn resolve_logical_line_delta_cursor(text: &str, cursor: usize, delta: isize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0;
    }

    let cursor = cursor.min(chars.len());
    let current_line = logical_line_index_at_cursor(text, cursor);
    let current_start = logical_line_start_cursor(text, cursor);
    let display_col = cursor.saturating_sub(current_start);
    let line_count = logical_line_count(text);
    let target_line = if delta.is_negative() {
        current_line.saturating_sub(delta.unsigned_abs())
    } else {
        (current_line + delta as usize).min(line_count.saturating_sub(1))
    };
    let target_start = start_of_logical_line_number_cursor(text, target_line + 1);
    let target_end = logical_line_end_cursor(text, target_start);
    (target_start + display_col).min(target_end)
}

fn next_vim_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());

    if let Some(current) = chars.get(i).copied() {
        if is_vim_word_char(current) {
            while i < chars.len() && is_vim_word_char(chars[i]) {
                i += 1;
            }
        } else if is_vim_punctuation(current) {
            while i < chars.len() && is_vim_punctuation(chars[i]) {
                i += 1;
            }
        }
    }

    while i < chars.len() && is_vim_whitespace(chars[i]) {
        i += 1;
    }
    i
}

fn prev_vim_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());

    while i > 0 && is_vim_whitespace(chars[i - 1]) {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }

    if is_vim_word_char(chars[i - 1]) {
        while i > 0 && is_vim_word_char(chars[i - 1]) {
            i -= 1;
        }
    } else if is_vim_punctuation(chars[i - 1]) {
        while i > 0 && is_vim_punctuation(chars[i - 1]) {
            i -= 1;
        }
    }
    i
}

fn end_of_vim_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());
    if i >= chars.len() {
        return chars.len();
    }

    i += 1;
    while i < chars.len() && is_vim_whitespace(chars[i]) {
        i += 1;
    }
    if i >= chars.len() {
        return chars.len();
    }

    if is_vim_word_char(chars[i]) {
        while i + 1 < chars.len() && is_vim_word_char(chars[i + 1]) {
            i += 1;
        }
    } else if is_vim_punctuation(chars[i]) {
        while i + 1 < chars.len() && is_vim_punctuation(chars[i + 1]) {
            i += 1;
        }
    }
    i
}

fn next_big_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());
    while i < chars.len() && !is_vim_whitespace(chars[i]) {
        i += 1;
    }
    while i < chars.len() && is_vim_whitespace(chars[i]) {
        i += 1;
    }
    i
}

fn prev_big_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0;
    }

    let mut i = cursor.min(chars.len().saturating_sub(1));
    if i > 0 && is_vim_whitespace(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && is_vim_whitespace(chars[i]) {
        i -= 1;
    }
    if i < chars.len() && !is_vim_whitespace(chars[i]) {
        while i > 0 && !is_vim_whitespace(chars[i - 1]) {
            i -= 1;
        }
    }
    i
}

fn end_of_big_word_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());
    if i >= chars.len() {
        return chars.len();
    }

    let at_end_of_word =
        !is_vim_whitespace(chars[i]) && (i + 1 >= chars.len() || is_vim_whitespace(chars[i + 1]));
    if at_end_of_word {
        i += 1;
        while i < chars.len() && is_vim_whitespace(chars[i]) {
            i += 1;
        }
    }
    if i >= chars.len() {
        return chars.len();
    }
    if is_vim_whitespace(chars[i]) {
        while i < chars.len() && is_vim_whitespace(chars[i]) {
            i += 1;
        }
    }
    if i >= chars.len() {
        return chars.len();
    }

    while i + 1 < chars.len() && !is_vim_whitespace(chars[i + 1]) {
        i += 1;
    }
    i
}

fn operator_range(
    text: &str,
    cursor: usize,
    target: usize,
    motion: &str,
    operator: VimOperator,
    count: usize,
) -> Option<(usize, usize, bool)> {
    let text_len = text.chars().count();
    let cursor = cursor.min(text_len);
    let target = target.min(text_len);
    let mut from = cursor.min(target);
    let mut to = cursor.max(target);
    let mut linewise = false;

    if matches!(operator, VimOperator::Change) && matches!(motion, "w" | "W") {
        to = change_word_motion_end(text, cursor, motion, count);
    } else if is_linewise_operator_motion(motion) {
        linewise = true;
        if let Some(next_newline) = next_newline_at_or_after(text, to) {
            to = next_newline + 1;
        } else {
            to = text_len;
            if from > 0 && char_at_char_index(text, from - 1) == Some('\n') {
                from -= 1;
            }
        }
    } else if is_inclusive_operator_motion(motion) && cursor <= target {
        to = next_grapheme_end(text, to).unwrap_or(to);
    }

    from = snap_operator_range_out_of_image_ref(text, from, true);
    to = snap_operator_range_out_of_image_ref(text, to, false);
    (from < to).then_some((from, to, linewise))
}

fn change_word_motion_end(text: &str, cursor: usize, motion: &str, count: usize) -> usize {
    let mut word_cursor = cursor;
    for _ in 0..count.max(1).saturating_sub(1) {
        word_cursor = if motion == "w" {
            next_vim_word_cursor(text, word_cursor)
        } else {
            next_big_word_cursor(text, word_cursor)
        };
    }
    let word_end = if motion == "w" {
        end_of_vim_word_cursor(text, word_cursor)
    } else {
        end_of_big_word_cursor(text, word_cursor)
    };
    next_grapheme_end(text, word_end).unwrap_or(word_end)
}

fn is_simple_operator_motion_char(ch: char) -> bool {
    matches!(
        ch,
        'h' | 'l' | 'j' | 'k' | 'w' | 'b' | 'e' | 'W' | 'B' | 'E' | '0' | '^' | '$'
    )
}

fn is_linewise_operator_motion(motion: &str) -> bool {
    matches!(motion, "j" | "k" | "G" | "gg")
}

fn is_inclusive_operator_motion(motion: &str) -> bool {
    matches!(motion, "e" | "E" | "$")
}

fn next_newline_at_or_after(text: &str, cursor: usize) -> Option<usize> {
    text.chars()
        .enumerate()
        .skip(cursor.min(text.chars().count()))
        .find_map(|(index, ch)| (ch == '\n').then_some(index))
}

fn char_at_char_index(text: &str, index: usize) -> Option<char> {
    text.chars().nth(index)
}

fn next_grapheme_end(text: &str, cursor: usize) -> Option<usize> {
    grapheme_ranges(text)
        .into_iter()
        .find(|(start, end, _)| *start >= cursor || *end > cursor)
        .map(|(_, end, _)| end)
}

fn snap_operator_range_out_of_image_ref(text: &str, cursor: usize, toward_start: bool) -> usize {
    for (start, end) in image_ref_ranges(text) {
        if cursor > start && cursor < end {
            return if toward_start { start } else { end };
        }
    }
    cursor
}

fn image_ref_ranges(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut ranges = Vec::new();
    let mut index = 0usize;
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
            }
            index = end;
        } else {
            index += 1;
        }
    }
    ranges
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

/// 回折外部编辑器中展开但未修改的 pasted text 内容。
pub fn recollapse_pasted_text_content(
    edited_prompt: &str,
    pasted_texts: &[PastedTextContent],
) -> String {
    let mut collapsed = edited_prompt.to_string();
    for content in pasted_texts {
        if content.content.is_empty() {
            continue;
        }
        let Some(content_index) = collapsed.find(&content.content) else {
            continue;
        };
        let num_lines = get_pasted_text_num_lines(&content.content);
        let reference = format_pasted_text_ref(content.id, num_lines);
        collapsed.replace_range(
            content_index..content_index + content.content.len(),
            &reference,
        );
    }
    collapsed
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

fn logical_line_start_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    chars[..cursor]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map(|index| index + 1)
        .unwrap_or(0)
}

fn logical_line_end_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    chars[cursor..]
        .iter()
        .position(|ch| *ch == '\n')
        .map(|index| cursor + index)
        .unwrap_or(chars.len())
}

fn first_non_blank_logical_line_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let start = logical_line_start_cursor(text, cursor);
    let end = logical_line_end_cursor(text, cursor);
    chars[start..end]
        .iter()
        .position(|ch| !ch.is_whitespace())
        .map(|index| start + index)
        .unwrap_or(start)
}

fn start_of_last_logical_line_cursor(text: &str) -> usize {
    text.chars()
        .collect::<Vec<_>>()
        .iter()
        .rposition(|ch| *ch == '\n')
        .map(|index| index + 1)
        .unwrap_or(0)
}

fn start_of_logical_line_number_cursor(text: &str, line_number: usize) -> usize {
    let target_line = line_number.saturating_sub(1);
    let mut current_line = 0usize;
    let mut line_start = 0usize;
    for (index, ch) in text.chars().enumerate() {
        if current_line == target_line {
            return index;
        }
        if ch == '\n' {
            current_line += 1;
            line_start = index + 1;
        }
    }
    if current_line == target_line {
        line_start
    } else {
        start_of_last_logical_line_cursor(text)
    }
}

fn logical_line_range_for_count(
    text: &str,
    cursor: usize,
    count: usize,
) -> Option<(usize, usize, usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }

    let cursor = cursor.min(chars.len());
    let current_line = chars[..cursor].iter().filter(|ch| **ch == '\n').count();
    let line_count = logical_line_count(text);
    if current_line >= line_count {
        return None;
    }

    let lines_to_affect = count.max(1).min(line_count - current_line);
    let line_start = logical_line_start_cursor(text, cursor);
    let mut line_end = line_start;
    for _ in 0..lines_to_affect {
        let next_newline = chars[line_end..]
            .iter()
            .position(|ch| *ch == '\n')
            .map(|index| line_end + index);
        line_end = next_newline.map(|index| index + 1).unwrap_or(chars.len());
    }

    Some((line_start, line_end, current_line, lines_to_affect))
}

fn logical_line_count(text: &str) -> usize {
    text.chars().filter(|ch| *ch == '\n').count() + 1
}

fn logical_line_index_at_cursor(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    chars[..cursor].iter().filter(|ch| **ch == '\n').count()
}

fn line_start_offset_from_lines(lines: &[&str], line: usize) -> usize {
    lines
        .iter()
        .take(line.min(lines.len()))
        .map(|line| line.chars().count() + 1)
        .sum()
}

fn last_editable_cursor(text: &str) -> usize {
    let len = text.chars().count();
    if len == 0 {
        0
    } else {
        let last_len = text
            .graphemes(true)
            .next_back()
            .map(|grapheme| grapheme.chars().count())
            .unwrap_or(1);
        len.saturating_sub(last_len.max(1))
    }
}

fn find_character(
    text: &str,
    cursor: usize,
    target: &str,
    find: FindMotion,
    count: usize,
) -> Option<usize> {
    if target.is_empty() {
        return None;
    }

    let ranges = grapheme_ranges(text);
    let cursor = cursor.min(text.chars().count());
    let forward = matches!(find, FindMotion::ForwardTo | FindMotion::ForwardTill);
    let till = matches!(find, FindMotion::ForwardTill | FindMotion::BackwardTill);
    let mut found = 0usize;

    if forward {
        for (start, end, grapheme) in ranges.into_iter().filter(|(start, _, _)| *start > cursor) {
            if grapheme == target {
                found += 1;
                if found == count.max(1) {
                    return if till {
                        Some(
                            prev_grapheme_start(text, start)
                                .unwrap_or(cursor)
                                .max(cursor),
                        )
                    } else {
                        Some(start)
                    };
                }
            }
            let _ = end;
        }
    } else {
        for (start, end, grapheme) in ranges
            .into_iter()
            .rev()
            .filter(|(_, end, _)| *end <= cursor)
        {
            if grapheme == target {
                found += 1;
                if found == count.max(1) {
                    return if till {
                        Some(end.min(cursor))
                    } else {
                        Some(start)
                    };
                }
            }
        }
    }

    None
}

fn replace_char_range_owned(text: &str, start: usize, end: usize, replacement: &str) -> String {
    let byte_start = char_to_byte_index(text, start);
    let byte_end = char_to_byte_index(text, end);
    let mut output = String::with_capacity(text.len() + replacement.len());
    output.push_str(&text[..byte_start]);
    output.push_str(replacement);
    output.push_str(&text[byte_end..]);
    output
}

fn char_to_byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

/// 将字节偏移转换为字符偏移。
///
/// `byte_index` 来自 `poem-vim` 的文本对象范围；PromptInput 内部统一使用字符偏移，
/// 因此必须在应用 operator 前转换回来。非 UTF-8 边界会向前落到已完整经过的字符数。
fn byte_to_char_index(text: &str, byte_index: usize) -> usize {
    let byte_index = byte_index.min(text.len());
    text.char_indices()
        .take_while(|(index, _)| *index < byte_index)
        .count()
}

/// 判断 Vim text object 类型字符是否受支持。
///
/// 支持集合与 `poem-vim::find_text_object` 对齐，避免 PromptInput 接受后续无法解析的对象。
fn is_text_object_type_char(ch: char) -> bool {
    matches!(
        ch,
        'w' | 'W' | '"' | '\'' | '`' | '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' | '<' | '>'
    )
}

/// 查找 PromptInput 使用的字符范围 text object。
///
/// `cursor`、返回的 `(start, end)` 均为字符偏移；底层 `poem-vim` 负责 1:1 的 text object
/// 业务语义并返回字节范围，本函数只做 offset 体系转换。
fn find_text_object_range(
    text: &str,
    cursor: usize,
    object_type: char,
    is_inner: bool,
) -> Option<(usize, usize)> {
    if !is_text_object_type_char(object_type) {
        return None;
    }
    let byte_cursor = char_to_byte_index(text, cursor);
    let range = poem_vim::find_text_object(text, byte_cursor, object_type, is_inner)?;
    let start = byte_to_char_index(text, range.start);
    let end = byte_to_char_index(text, range.end);
    (start < end).then_some((start, end))
}

fn grapheme_ranges(text: &str) -> Vec<(usize, usize, &str)> {
    text.grapheme_indices(true)
        .map(|(byte_start, grapheme)| {
            let start = text[..byte_start].chars().count();
            let end = start + grapheme.chars().count();
            (start, end, grapheme)
        })
        .collect()
}

fn grapheme_range_at_or_after(text: &str, cursor: usize) -> Option<(usize, usize, &str)> {
    let cursor = cursor.min(text.chars().count());
    grapheme_ranges(text)
        .into_iter()
        .find(|(start, end, _)| *start >= cursor || *end > cursor)
}

fn prev_grapheme_start(text: &str, cursor: usize) -> Option<usize> {
    grapheme_ranges(text)
        .into_iter()
        .take_while(|(_, end, _)| *end <= cursor)
        .map(|(start, _, _)| start)
        .last()
}

fn is_vim_word_char(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric() || is_unicode_mark(ch)
}

fn is_vim_whitespace(ch: char) -> bool {
    ch.is_whitespace()
}

fn is_vim_punctuation(ch: char) -> bool {
    !is_vim_whitespace(ch) && !is_vim_word_char(ch)
}

fn is_unicode_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036f
            | 0x0483..=0x0489
            | 0x0591..=0x05bd
            | 0x05bf
            | 0x05c1..=0x05c2
            | 0x05c4..=0x05c5
            | 0x05c7
            | 0x0610..=0x061a
            | 0x064b..=0x065f
            | 0x0670
            | 0x06d6..=0x06dc
            | 0x06df..=0x06e4
            | 0x06e7..=0x06e8
            | 0x06ea..=0x06ed
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x20d0..=0x20ff
            | 0xfe20..=0xfe2f
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PastedTextRef {
    id: usize,
    start: usize,
    end: usize,
}

fn parse_pasted_text_refs(input: &str) -> Vec<PastedTextRef> {
    const PREFIX: &str = "[Pasted text #";
    let mut refs = Vec::new();
    let mut search_from = 0;

    while let Some(relative_start) = input[search_from..].find(PREFIX) {
        let start = search_from + relative_start;
        let id_start = start + PREFIX.len();
        let Some((id, after_id)) = parse_decimal_prefix(&input[id_start..]) else {
            search_from = id_start;
            continue;
        };
        let rest = &input[id_start + after_id..];
        let Some(end_relative) = rest.find(']') else {
            break;
        };
        let inside_suffix = &rest[..end_relative];
        if !(inside_suffix.is_empty()
            || inside_suffix.starts_with(" +") && inside_suffix.ends_with(" lines"))
        {
            search_from = id_start + after_id;
            continue;
        }
        let end = id_start + after_id + end_relative + 1;
        refs.push(PastedTextRef { id, start, end });
        search_from = end;
    }

    refs
}

fn parse_image_ref_ids(input: &str) -> Vec<usize> {
    const PREFIX: &str = "[Image #";
    let mut ids = Vec::new();
    let mut search_from = 0;

    while let Some(relative_start) = input[search_from..].find(PREFIX) {
        let start = search_from + relative_start;
        let id_start = start + PREFIX.len();
        let Some((id, after_id)) = parse_decimal_prefix(&input[id_start..]) else {
            search_from = id_start;
            continue;
        };
        let close = id_start + after_id;
        if input[close..].starts_with(']') {
            ids.push(id);
            search_from = close + 1;
        } else {
            search_from = close;
        }
    }

    ids
}

/// 判断两次 prompt 快照之间是否存在需要 undo 记录的变化。
///
/// `before` 是操作前快照；`after` 是操作后快照。undo 恢复会同时恢复光标，
/// 但旧 PromptInput 只在内容变化前 pushToBuffer，纯光标移动不应产生 undo 项。
fn prompt_undo_content_changed(before: &PromptUndoEntry, after: &PromptUndoEntry) -> bool {
    before.text != after.text
        || before.pasted_texts != after.pasted_texts
        || before.pasted_images != after.pasted_images
        || before.next_paste_id != after.next_paste_id
        || before.pending_space_after_image != after.pending_space_after_image
}

fn parse_decimal_prefix(input: &str) -> Option<(usize, usize)> {
    let mut value = 0usize;
    let mut consumed = 0usize;
    for ch in input.chars() {
        let Some(digit) = ch.to_digit(10) else {
            break;
        };
        value = value.saturating_mul(10).saturating_add(digit as usize);
        consumed += ch.len_utf8();
    }
    (consumed > 0 && value > 0).then_some((value, consumed))
}

/// 渲染输入框（带行号）。
pub fn render_input_with_line_numbers(input: &TextInputState, placeholder: &str) -> UiNode {
    if input.text.is_empty() {
        return UiNode::row(vec![
            UiNode::styled_text("  1 │ ", TextStyle::dim()),
            UiNode::styled_text(placeholder, TextStyle::dim()),
        ]);
    }

    let lines: Vec<&str> = input.text.split('\n').collect();
    let rows: Vec<UiNode> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            UiNode::row(vec![
                UiNode::styled_text(format!("{:>3} │ ", i + 1), TextStyle::dim()),
                UiNode::text(*line),
            ])
        })
        .collect();
    UiNode::column(rows)
}

/// 建议来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSource {
    /// 历史记录。
    History,
    /// 命令。
    Command,
    /// 文件路径。
    FilePath,
    /// 模型名称。
    Model,
    /// 自定义。
    Custom,
}

/// 输入建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSuggestion {
    /// 显示文本。
    pub label: String,
    /// 插入值。
    pub value: String,
    /// 来源。
    pub source: SuggestionSource,
    /// 说明。
    pub description: Option<String>,
    /// 匹配分数（用于排序）。
    pub score: i32,
}

impl InputSuggestion {
    /// 创建建议。
    pub fn new(
        label: impl Into<String>,
        value: impl Into<String>,
        source: SuggestionSource,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            source,
            description: None,
            score: 0,
        }
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置分数。
    pub fn with_score(mut self, score: i32) -> Self {
        self.score = score;
        self
    }

    /// 来源图标。
    pub fn source_icon(&self) -> char {
        match self.source {
            SuggestionSource::History => '↻',
            SuggestionSource::Command => '/',
            SuggestionSource::FilePath => '📁',
            SuggestionSource::Model => '🤖',
            SuggestionSource::Custom => '✦',
        }
    }
}

/// 建议提供者。
#[derive(Debug, Clone)]
pub struct SuggestionProvider {
    /// 可用命令列表。
    commands: Vec<CommandEntry>,
    /// 最近使用的文件路径。
    recent_files: Vec<String>,
    /// 可用模型列表。
    models: Vec<String>,
    /// 最大建议数。
    max_suggestions: usize,
}

/// 命令条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    /// 命令名称。
    pub name: String,
    /// 命令说明。
    pub description: String,
    /// 别名。
    pub aliases: Vec<String>,
}

impl CommandEntry {
    /// 创建命令条目。
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            aliases: Vec::new(),
        }
    }

    /// 添加别名。
    pub fn with_alias(mut self, alias: impl Into<String>) -> Self {
        self.aliases.push(alias.into());
        self
    }
}

impl Default for SuggestionProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl SuggestionProvider {
    /// 创建建议提供者。
    pub fn new() -> Self {
        Self {
            commands: Self::default_commands(),
            recent_files: Vec::new(),
            models: Vec::new(),
            max_suggestions: 10,
        }
    }

    /// 默认命令列表。
    fn default_commands() -> Vec<CommandEntry> {
        vec![
            CommandEntry::new("help", "Show help information"),
            CommandEntry::new("clear", "Clear conversation history")
                .with_alias("reset")
                .with_alias("new"),
            CommandEntry::new("exit", "Exit PoemAI").with_alias("quit"),
            CommandEntry::new("model", "Show current model"),
            CommandEntry::new("status", "Show status information"),
            CommandEntry::new("tokens", "Show token usage statistics"),
            CommandEntry::new("compact", "Compact conversation history"),
            CommandEntry::new("diff", "Show file changes"),
            CommandEntry::new("export", "Export conversation to file"),
            CommandEntry::new("doctor", "Run diagnostic checks"),
            CommandEntry::new("settings", "Open settings"),
            CommandEntry::new("theme", "Change theme"),
        ]
    }

    /// 设置最大建议数。
    pub fn with_max_suggestions(mut self, max: usize) -> Self {
        self.max_suggestions = max;
        self
    }

    /// 添加最近文件。
    pub fn add_recent_file(&mut self, path: impl Into<String>) {
        let path = path.into();
        self.recent_files.retain(|f| f != &path);
        self.recent_files.insert(0, path);
        if self.recent_files.len() > 50 {
            self.recent_files.truncate(50);
        }
    }

    /// 设置可用模型。
    pub fn set_models(&mut self, models: Vec<String>) {
        self.models = models;
    }

    /// 获取建议。
    pub fn get_suggestions(&self, input: &str, history: &[String]) -> Vec<InputSuggestion> {
        if input.is_empty() {
            return self.get_recent_suggestions(history);
        }

        let mut suggestions = Vec::new();

        // 命令建议
        if let Some(query) = input.strip_prefix('/') {
            for cmd in &self.commands {
                let score = fuzzy_match(query, &cmd.name);
                if score > 0 {
                    suggestions.push(
                        InputSuggestion::new(
                            format!("/{}", cmd.name),
                            format!("/{}", cmd.name),
                            SuggestionSource::Command,
                        )
                        .with_description(&cmd.description)
                        .with_score(score),
                    );
                }
                // 检查别名
                for alias in &cmd.aliases {
                    let score = fuzzy_match(query, alias);
                    if score > 0 {
                        suggestions.push(
                            InputSuggestion::new(
                                format!("/{alias}"),
                                format!("/{}", cmd.name),
                                SuggestionSource::Command,
                            )
                            .with_description(&cmd.description)
                            .with_score(score - 10), // 别名分数稍低
                        );
                    }
                }
            }
        } else {
            // 历史建议
            for hist in history.iter().rev().take(100) {
                let score = fuzzy_match(input, hist);
                if score > 0 {
                    suggestions.push(
                        InputSuggestion::new(hist, hist, SuggestionSource::History)
                            .with_score(score),
                    );
                }
            }

            // 文件路径建议
            if input.contains('/') || input.contains('\\') {
                for file in &self.recent_files {
                    let score = fuzzy_match(input, file);
                    if score > 0 {
                        suggestions.push(
                            InputSuggestion::new(file, file, SuggestionSource::FilePath)
                                .with_score(score - 5),
                        );
                    }
                }
            }
        }

        // 按分数排序
        suggestions.sort_by(|a, b| b.score.cmp(&a.score));
        suggestions.truncate(self.max_suggestions);
        suggestions
    }

    /// 获取最近使用的建议。
    fn get_recent_suggestions(&self, history: &[String]) -> Vec<InputSuggestion> {
        history
            .iter()
            .rev()
            .take(5)
            .enumerate()
            .map(|(i, hist)| {
                InputSuggestion::new(hist, hist, SuggestionSource::History)
                    .with_score(100 - i as i32)
            })
            .collect()
    }

    /// 渲染建议面板。
    pub fn render_suggestions(suggestions: &[InputSuggestion], selected: Option<usize>) -> UiNode {
        if suggestions.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.8883a7f43780"),
            TextStyle::dim(),
        ));

        for (i, suggestion) in suggestions.iter().enumerate() {
            let is_selected = selected == Some(i);
            let pointer = if is_selected { "▸ " } else { "  " };
            let icon = suggestion.source_icon();
            let desc = suggestion
                .description
                .as_deref()
                .map(|d| truncate_with_ellipsis(d, SUGGESTION_DESCRIPTION_WIDTH));
            let style = if is_selected {
                TextStyle::color(crate::TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            let mut parts = vec![
                UiNode::styled_text(pointer, style.clone()),
                UiNode::styled_text(format!("{icon} "), TextStyle::dim()),
                UiNode::styled_text(
                    truncate_with_ellipsis(&suggestion.label, SUGGESTION_LABEL_WIDTH),
                    style,
                ),
            ];
            if let Some(desc) = desc {
                parts.push(UiNode::styled_text(" - ", TextStyle::dim()));
                parts.push(UiNode::styled_text(desc, TextStyle::dim()));
            }
            rows.push(UiNode::row(parts));
        }

        UiNode::column(rows)
    }
}

fn truncate_with_ellipsis(text: &str, width: usize) -> String {
    if text_display_width(text) <= width {
        return text.to_string();
    }
    format!("{}…", truncate_display_width(text, width.saturating_sub(1)))
}

/// 模糊匹配算法。
///
/// 返回匹配分数，0 表示不匹配。
fn fuzzy_match(query: &str, target: &str) -> i32 {
    let query_lower = query.to_lowercase();
    let target_lower = target.to_lowercase();

    // 精确前缀匹配
    if target_lower.starts_with(&query_lower) {
        return 100 + (query.len() as i32);
    }

    // 包含匹配
    if target_lower.contains(&query_lower) {
        return 50 + (query.len() as i32);
    }

    // 模糊匹配
    let mut score = 0;
    let mut query_chars = query_lower.chars();
    let mut current_query_char = query_chars.next();

    for target_char in target_lower.chars() {
        if let Some(qc) = current_query_char
            && target_char == qc
        {
            score += 10;
            current_query_char = query_chars.next();
        }
    }

    // 所有查询字符都匹配
    if current_query_char.is_none() && score > 0 {
        score
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_input_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PromptInputStateV2::new(false);
        assert_eq!(state.mode, InputMode::Insert);
        assert!(state.history.is_empty());
        assert!(state.completions.is_empty());
    }

    #[test]
    fn prompt_input_vim_mode() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.apply_key(&KeyEvent::plain(KeyCode::Escape)).unwrap();
        assert_eq!(state.mode, InputMode::Normal);
        state.apply_key(&KeyEvent::char('i')).unwrap();
        assert_eq!(state.mode, InputMode::Insert);
    }

    #[test]
    fn prompt_input_command_mode() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.apply_key(&KeyEvent::char('/')).unwrap();
        assert_eq!(state.mode, InputMode::Command);
        assert_eq!(state.input.text, "/");
    }

    #[test]
    fn prompt_input_history() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("first", false);
        state.submit();
        state.input = TextInputState::with_text("second", false);
        state.submit();
        assert_eq!(state.history.len(), 2);
        // 向上应首先转到最近的
        state.history_prev();
        assert_eq!(state.input.text, "second");
        // 再次向上应转到更早的
        state.history_prev();
        assert_eq!(state.input.text, "first");
        // 向下应转到更新的
        state.history_next();
        assert_eq!(state.input.text, "second");
    }

    #[test]
    fn prompt_input_multiline_enter_shortcuts_match_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("hello", true);
        state
            .apply_key(&KeyEvent {
                code: KeyCode::Enter,
                modifiers: crate::KeyModifiers {
                    ctrl: false,
                    alt: false,
                    shift: true,
                },
                raw: String::new(),
            })
            .unwrap();
        assert_eq!(state.input.text, "hello\n");
        assert_eq!(state.input.cursor, "hello\n".chars().count());

        state
            .apply_key(&KeyEvent {
                code: KeyCode::Enter,
                modifiers: crate::KeyModifiers {
                    ctrl: false,
                    alt: true,
                    shift: false,
                },
                raw: String::new(),
            })
            .unwrap();
        assert_eq!(state.input.text, "hello\n\n");
    }

    #[test]
    fn prompt_input_multiline_backslash_enter_replaces_backslash_with_newline() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("hello\\", true);
        state.apply_key(&KeyEvent::plain(KeyCode::Enter)).unwrap();

        assert_eq!(state.input.text, "hello\n");
        assert_eq!(state.input.cursor, "hello\n".chars().count());
    }

    #[test]
    fn prompt_input_multiline_up_down_moves_cursor_before_history() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.history = vec!["old prompt".to_string()];
        state.input = TextInputState::with_text("first\nsecond", true);
        state.input.cursor = "first\nsecond".chars().count();

        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.input.cursor, "first".chars().count());
        assert_eq!(state.history_index, None);

        state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.input.cursor, "first\nsecon".chars().count());
        assert_eq!(state.history_index, None);

        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(state.input.text, "old prompt");
        assert_eq!(state.history_index, Some(0));
    }

    #[test]
    fn prompt_input_multiline_up_down_uses_wrapped_visual_lines_before_history() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.set_input_columns(5);
        state.history = vec!["old prompt".to_string()];
        state.input = TextInputState::with_text("abcdef", true);
        state.input.cursor = "abcdef".chars().count();

        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(state.input.text, "abcdef");
        assert_eq!(state.input.cursor, 1);
        assert_eq!(state.history_index, None);

        state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        assert_eq!(state.input.text, "abcdef");
        assert_eq!(state.input.cursor, "abcdef".chars().count());
        assert_eq!(state.history_index, None);

        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(state.input.text, "old prompt");
        assert_eq!(state.history_index, Some(0));
    }

    #[test]
    fn prompt_input_visual_line_movement_preserves_cjk_display_column() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.set_input_columns(4);
        state.input = TextInputState::with_text("你好ab", true);
        state.input.cursor = "你好ab".chars().count();

        state.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(state.input.cursor, "你".chars().count());

        state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        assert_eq!(state.input.cursor, "你好ab".chars().count());
    }

    #[test]
    fn prompt_input_click_position_uses_current_input_columns() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.set_input_columns(3);
        state.input = TextInputState::with_text("abcdef", true);

        state.set_cursor_from_input_click(1, 2, None);

        assert_eq!(state.input.cursor, "abcdef".chars().count());
    }

    #[test]
    fn prompt_input_paste_normalizes_short_text_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.paste("\x1b[31mred\x1b[0m\r\ttext").unwrap();

        assert_eq!(state.input.text, "red\n    text");
        assert!(state.pasted_texts.is_empty());
    }

    #[test]
    fn prompt_input_paste_large_text_inserts_legacy_reference() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        let text = format!("{}{}", "a".repeat(PASTE_THRESHOLD + 1), "\nline2\nline3");
        state.paste(&text).unwrap();

        assert_eq!(state.input.text, "[Pasted text #1 +2 lines]");
        assert_eq!(state.pasted_texts.len(), 1);
        assert_eq!(state.pasted_texts[0].id, 1);
        assert_eq!(state.pasted_texts[0].content, text);
        assert_eq!(state.next_paste_id, 2);
    }

    #[test]
    fn prompt_input_paste_threshold_uses_utf16_length_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut at_threshold = PromptInputStateV2::new(true);
        at_threshold
            .paste(&"🙂".repeat(PASTE_THRESHOLD / 2))
            .unwrap();

        assert_eq!(at_threshold.input.text, "🙂".repeat(PASTE_THRESHOLD / 2));
        assert!(at_threshold.pasted_texts.is_empty());

        let mut over_threshold = PromptInputStateV2::new(true);
        over_threshold
            .paste(&format!("{}a", "🙂".repeat(PASTE_THRESHOLD / 2)))
            .unwrap();

        assert_eq!(over_threshold.input.text, "[Pasted text #1]");
        assert_eq!(over_threshold.pasted_texts.len(), 1);
    }

    #[test]
    fn prompt_input_paste_too_many_visible_lines_inserts_reference() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.paste("one\ntwo\nthree\nfour").unwrap();

        assert_eq!(state.input.text, "[Pasted text #1 +3 lines]");
        assert_eq!(state.pasted_texts[0].content, "one\ntwo\nthree\nfour");
    }

    #[test]
    fn prompt_input_expands_pasted_text_refs_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.pasted_texts = vec![
            PastedTextContent {
                id: 1,
                content: "alpha [Pasted text #2]".to_string(),
            },
            PastedTextContent {
                id: 2,
                content: "beta".to_string(),
            },
        ];

        let expanded = state.expand_pasted_text_refs(
            "before [Pasted text #1 +3 lines] middle [Pasted text #2] after",
        );

        assert_eq!(expanded, "before alpha [Pasted text #2] middle beta after");
    }

    #[test]
    fn prompt_input_expand_pasted_text_refs_leaves_missing_refs_unchanged() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PromptInputStateV2::new(true);

        assert_eq!(
            state.expand_pasted_text_refs("keep [Pasted text #42 +2 lines]"),
            "keep [Pasted text #42 +2 lines]"
        );
    }

    #[test]
    fn prompt_input_recollapses_unmodified_pasted_text_after_external_editor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.pasted_texts = vec![PastedTextContent {
            id: 1,
            content: "one\ntwo\nthree".to_string(),
        }];

        let collapsed = state.recollapse_pasted_text_content("before one\ntwo\nthree after");

        assert_eq!(collapsed, "before [Pasted text #1 +2 lines] after");
    }

    #[test]
    fn prompt_input_recollapse_leaves_modified_pasted_text_expanded() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.pasted_texts = vec![PastedTextContent {
            id: 1,
            content: "one\ntwo\nthree".to_string(),
        }];

        let collapsed =
            state.recollapse_pasted_text_content("before one\ntwo changed\nthree after");

        assert_eq!(collapsed, "before one\ntwo changed\nthree after");
    }

    #[test]
    fn prompt_input_recollapse_handles_multiple_pasted_text_refs_in_order() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let collapsed = recollapse_pasted_text_content(
            "alpha long first paste beta second paste",
            &[
                PastedTextContent {
                    id: 1,
                    content: "long first paste".to_string(),
                },
                PastedTextContent {
                    id: 2,
                    content: "second paste".to_string(),
                },
            ],
        );

        assert_eq!(collapsed, "alpha [Pasted text #1] beta [Pasted text #2]");
    }

    #[test]
    fn prompt_input_paste_image_inserts_legacy_image_ref() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);

        let id = state.paste_image(
            "base64-image",
            Some("image/jpeg"),
            Some("shot.jpg"),
            Some("C:/shot.jpg"),
        );

        assert_eq!(id, 1);
        assert_eq!(state.input.text, "[Image #1]");
        assert_eq!(state.pasted_images.len(), 1);
        assert_eq!(state.pasted_images[0].id, 1);
        assert_eq!(state.pasted_images[0].content, "base64-image");
        assert_eq!(state.pasted_images[0].media_type, "image/jpeg");
        assert_eq!(state.pasted_images[0].filename, "shot.jpg");
        assert_eq!(state.pasted_images[0].dimensions, None);
        assert_eq!(
            state.pasted_images[0].source_path.as_deref(),
            Some("C:/shot.jpg")
        );
        assert!(state.pending_space_after_image);
    }

    #[test]
    fn prompt_input_paste_image_lazy_space_matches_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);

        state.paste_image("first", None, None, None);
        state.paste_image("second", None, None, None);
        assert_eq!(state.input.text, "[Image #1] [Image #2]");

        state.apply_key(&KeyEvent::char('h')).unwrap();
        assert_eq!(state.input.text, "[Image #1] [Image #2] h");
        assert!(!state.pending_space_after_image);
    }

    #[test]
    fn prompt_input_empty_bang_paste_enters_command_mode_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);

        state.paste("!npm test").unwrap();

        assert_eq!(state.mode, InputMode::Command);
        assert_eq!(state.input.text, "npm test");
        assert_eq!(state.input.cursor, "npm test".chars().count());
    }

    #[test]
    fn prompt_input_nonempty_bang_paste_stays_prompt_text_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input.set_text("before ");

        state.paste("!npm test").unwrap();

        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.input.text, "before !npm test");
    }

    #[test]
    fn prompt_input_prunes_unreferenced_images() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.paste_image("first", None, None, None);
        state.paste_image("second", None, None, None);

        state.prune_unreferenced_images("keep [Image #2]");

        assert_eq!(state.pasted_images.len(), 1);
        assert_eq!(state.pasted_images[0].id, 2);
    }

    #[test]
    fn prompt_input_vim_undo_restores_previous_prompt_text_and_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('b')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        assert_eq!(state.input.text, "abc");
        assert_eq!(state.input.cursor, 3);
        assert_eq!(state.undo_stack.len(), 3);
        assert_eq!(
            state.undo_stack.last().map(|entry| entry.text.as_str()),
            Some("ab")
        );

        state.apply_key(&KeyEvent::plain(KeyCode::Escape)).unwrap();
        assert_eq!(
            state.undo_stack.last().map(|entry| entry.text.as_str()),
            Some("ab")
        );
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('u')))
            .unwrap();

        assert_eq!(state.input.text, "ab");
        assert_eq!(state.input.cursor, 2);
        assert_eq!(state.mode, InputMode::Normal);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('u')))
            .unwrap();
        assert_eq!(state.input.text, "a");
        assert_eq!(state.input.cursor, 1);
    }

    #[test]
    fn prompt_input_vim_undo_after_operator_delete_restores_text_cursor_and_keeps_register() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three", false);
        state.input.cursor = "one ".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "one three");
        assert_eq!(state.vim_register, "two ");

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('u')))
            .unwrap();

        assert_eq!(state.input.text, "one two three");
        assert_eq!(state.input.cursor, "one ".chars().count());
        assert_eq!(state.vim_register, "two ");
        assert_eq!(state.pending_operator, None);
    }

    #[test]
    fn prompt_input_vim_undo_restores_pasted_text_and_image_snapshots() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        let large_text = format!("{}\nline2\nline3", "a".repeat(PASTE_THRESHOLD + 1));
        state.paste(&large_text).unwrap();
        assert_eq!(state.input.text, "[Pasted text #1 +2 lines]");
        assert_eq!(state.pasted_texts.len(), 1);
        assert_eq!(state.next_paste_id, 2);

        state.mode = InputMode::Normal;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('u')))
            .unwrap();

        assert_eq!(state.input.text, "");
        assert!(state.pasted_texts.is_empty());
        assert_eq!(state.next_paste_id, 1);

        state.mode = InputMode::Insert;
        state.paste_image("image-data", Some("image/png"), Some("shot.png"), None);
        assert_eq!(state.input.text, "[Image #1]");
        assert_eq!(state.pasted_images.len(), 1);
        assert_eq!(state.next_paste_id, 2);

        state.mode = InputMode::Normal;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('u')))
            .unwrap();

        assert_eq!(state.input.text, "");
        assert!(state.pasted_images.is_empty());
        assert_eq!(state.next_paste_id, 1);
        assert!(!state.pending_space_after_image);
    }

    #[test]
    fn prompt_input_completion() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false).with_completions(vec![
            CompletionItem::new("read", "read").with_description("Read a file"),
            CompletionItem::new("write", "write").with_description("Write a file"),
        ]);
        state.apply_key(&KeyEvent::plain(KeyCode::Tab)).unwrap();
        assert_eq!(state.completion_index, Some(0));
        state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        assert_eq!(state.completion_index, Some(1));
        state.apply_key(&KeyEvent::plain(KeyCode::Enter)).unwrap();
        assert_eq!(state.input.text, "write");
        assert_eq!(state.completion_index, None);
    }

    #[test]
    fn prompt_input_enter_after_slash_completion_executes_completed_command() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false).with_completions(vec![
            CompletionItem::new("/help", "/help").with_description("Show help"),
        ]);
        state.input = TextInputState::with_text("/he", false);
        state.input.cursor = 3;
        state.apply_key(&KeyEvent::plain(KeyCode::Tab)).unwrap();

        let first = state.apply_key(&KeyEvent::plain(KeyCode::Enter)).unwrap();
        assert_eq!(first, PromptInputActionV2::Command("/help".to_string()));
        assert_eq!(state.input.text, "");
        assert_eq!(state.completion_index, None);

        state.completion_index = Some(0);
        let second = state.apply_key(&KeyEvent::plain(KeyCode::Enter)).unwrap();
        assert_eq!(second, PromptInputActionV2::Command("/help".to_string()));
        assert_eq!(state.input.text, "");
        assert_eq!(state.completion_index, None);
    }

    #[test]
    fn prompt_input_completion_is_compact_and_tab_preserves_argument_editing() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false).with_completions(vec![
            CompletionItem::new("/help", "/help").with_description(
                "A long description with many words that should fit narrow terminals",
            ),
        ]);
        state.set_input_columns(24);
        state.input.set_text("/he");
        state.completion_index = Some(0);
        if let UiNode::Box { children, .. } = state.render_without_mode_indicator() {
            assert!(
                !children
                    .iter()
                    .any(|node| matches!(node, UiNode::EmptyLine))
            );
        } else {
            panic!("expected column");
        }
        state.apply_key(&KeyEvent::plain(KeyCode::Tab)).unwrap();
        assert_eq!(state.input.text, "/help ");
        assert!(state.completion_index.is_none());
    }

    #[test]
    fn prompt_input_completion_navigation_scrolls_visible_window() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let completions = (0..12)
            .map(|i| CompletionItem::new(format!("/cmd{i}"), format!("/cmd{i}")))
            .collect::<Vec<_>>();
        let mut state = PromptInputStateV2::new(false).with_completions(completions);

        state.apply_key(&KeyEvent::plain(KeyCode::Tab)).unwrap();
        for _ in 0..9 {
            state.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        }

        assert_eq!(state.completion_index, Some(9));
        assert_eq!(state.completion_scroll_offset, 2);
        let rendered = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        )
        .render(&state.render());
        assert!(rendered.contains("more above"));
        assert!(rendered.contains("/cmd9"));
        assert!(!rendered.contains("/cmd0"));
    }

    #[test]
    fn prompt_input_mentions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false).with_mentions(vec![
            MentionCandidateV2::new("file.rs", "@file.rs", "file"),
            MentionCandidateV2::new("agent", "@agent", "agent"),
        ]);
        state.input = TextInputState::with_text("@fi", false);
        state.input.cursor = 3;
        let matches = state.mention_matches();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].label, "file.rs");
    }

    #[test]
    fn prompt_input_submit() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello", false);
        let result = state.submit();
        assert_eq!(result, Some("hello".to_string()));
        assert!(state.input.text.is_empty());
        assert_eq!(state.history.len(), 1);
    }

    #[test]
    fn prompt_input_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("test input", false);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("test input"));
    }

    #[test]
    fn prompt_input_render_uses_wrapped_input_columns() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.set_input_columns(5);
        state.input = TextInputState::with_text("abcdefghij", true);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert_eq!(output, "> abcde\nfghij|");
    }

    #[test]
    fn prompt_input_render_without_mode_indicator_omits_internal_mode_label() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.mode = InputMode::Normal;
        state.input = TextInputState::with_text("edit", true);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        assert!(renderer.render(&state.render()).contains("[NORMAL]"));
        assert!(
            !renderer
                .render(&state.render_without_mode_indicator())
                .contains("[NORMAL]")
        );
    }

    #[test]
    fn prompt_input_logical_cursor_can_blink_without_changing_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("edit", true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let visible = renderer.render(&state.render_without_mode_indicator_with_cursor(true));
        let hidden = renderer.render(&state.render_without_mode_indicator_with_cursor(false));
        assert!(visible.contains('|'));
        assert!(!hidden.contains('|'));
        assert!(visible.contains("edit"));
        assert!(hidden.contains("edit"));
    }

    #[test]
    fn prompt_input_render_shows_queued_commands_preview() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.enqueue("first queued", "user");
        state.enqueue(r#"{"type":"idle_notification","reason":"done"}"#, "task");
        state.enqueue("second queued", "paste");

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Queued commands (2)"));
        assert!(output.contains("> first queued"));
        assert!(output.contains("> second queued"));
        assert!(!output.contains("idle_notification"));
    }

    #[test]
    fn prompt_input_render_collapses_extra_task_notification_queue_items() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state
            .command_queue
            .push(QueuedCommand::new("task 1", "task").with_mode("task-notification"));
        state
            .command_queue
            .push(QueuedCommand::new("task 2", "task").with_mode("task-notification"));
        state
            .command_queue
            .push(QueuedCommand::new("task 3", "task").with_mode("task-notification"));
        state
            .command_queue
            .push(QueuedCommand::new("task 4", "task").with_mode("task-notification"));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Queued commands (3)"));
        assert!(output.contains("> task 1"));
        assert!(output.contains("> task 2"));
        assert!(!output.contains("> task 3"));
        assert!(output.contains("+2 more tasks completed"));
    }

    #[test]
    fn prompt_input_command_matches() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("/he", false);
        let matches = state.command_matches();
        assert_eq!(matches, vec!["help"]);
    }

    #[test]
    fn prompt_input_word_motion() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello world foo", false);
        state.input.cursor = 0; // Start at beginning
        state.mode = InputMode::Normal;
        state.move_word_forward();
        assert_eq!(state.input.cursor, 6); // after "hello "
        state.move_word_forward();
        assert_eq!(state.input.cursor, 12); // after "world "
        state.move_word_backward();
        assert_eq!(state.input.cursor, 6); // back to "world"
    }

    #[test]
    fn prompt_input_vim_word_motion_splits_punctuation_like_legacy_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello-world! foo", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state.move_word_forward();
        assert_eq!(state.input.cursor, 5);
        state.move_word_forward();
        assert_eq!(state.input.cursor, 6);
        state.move_word_forward();
        assert_eq!(state.input.cursor, 11);
        state.move_word_forward();
        assert_eq!(state.input.cursor, 13);
        state.move_word_backward();
        assert_eq!(state.input.cursor, 11);
        state.move_word_backward();
        assert_eq!(state.input.cursor, 6);
        state.move_word_backward();
        assert_eq!(state.input.cursor, 5);
        state.move_word_backward();
        assert_eq!(state.input.cursor, 0);
    }

    #[test]
    fn prompt_input_vim_word_end_splits_punctuation_like_legacy_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello-world! foo", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('e')))
            .unwrap();
        assert_eq!(state.input.cursor, 4);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('e')))
            .unwrap();
        assert_eq!(state.input.cursor, 5);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('e')))
            .unwrap();
        assert_eq!(state.input.cursor, 10);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('e')))
            .unwrap();
        assert_eq!(state.input.cursor, 11);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('e')))
            .unwrap();
        assert_eq!(state.input.cursor, 15);
    }

    #[test]
    fn prompt_input_vim_big_word_motion_treats_punctuation_as_part_of_word() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello-world! foo", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('W')))
            .unwrap();
        assert_eq!(state.input.cursor, 13);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('W')))
            .unwrap();
        assert_eq!(state.input.cursor, 16);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('B')))
            .unwrap();
        assert_eq!(state.input.cursor, 13);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('B')))
            .unwrap();
        assert_eq!(state.input.cursor, 0);
    }

    #[test]
    fn prompt_input_vim_big_word_end_treats_punctuation_as_part_of_word() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello-world! foo", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('E')))
            .unwrap();
        assert_eq!(state.input.cursor, 11);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('E')))
            .unwrap();
        assert_eq!(state.input.cursor, 15);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('E')))
            .unwrap();
        assert_eq!(state.input.cursor, 16);
    }

    #[test]
    fn prompt_input_vim_line_motions_use_logical_line_boundaries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\n  second\nthird", true);
        state.input.cursor = "first\n  sec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('0')))
            .unwrap();
        assert_eq!(state.input.cursor, "first\n".chars().count());

        state.input.cursor = "first\n  sec".chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('^')))
            .unwrap();
        assert_eq!(state.input.cursor, "first\n  ".chars().count());

        state.input.cursor = "first\n  sec".chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('$')))
            .unwrap();
        assert_eq!(state.input.cursor, "first\n  second".chars().count());
    }

    #[test]
    fn prompt_input_vim_insert_line_commands_match_legacy_cursor_positions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\n  second\nthird", true);
        state.input.cursor = "first\n  sec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('I')))
            .unwrap();
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.input.cursor, "first\n  ".chars().count());

        state.mode = InputMode::Normal;
        state.input.cursor = "first\n  sec".chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('A')))
            .unwrap();
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.input.cursor, "first\n  second".chars().count());
    }

    #[test]
    fn prompt_input_vim_logical_line_and_file_motions_match_legacy_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("short\nmuch longer\nend", true);
        state.input.cursor = "short\nmuch".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('j')))
            .unwrap();
        assert_eq!(
            state.input.cursor,
            "short\nmuch longer\nend".chars().count()
        );

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('k')))
            .unwrap();
        assert_eq!(state.input.cursor, "short\nmuc".chars().count());

        state.input.cursor = state.input.text.chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('k')))
            .unwrap();
        assert_eq!(state.input.cursor, "short\nmuc".chars().count());

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('G')))
            .unwrap();
        assert_eq!(state.input.cursor, "short\nmuch longer\n".chars().count());

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();
        assert!(state.pending_g_motion);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();
        assert_eq!(state.input.cursor, 0);
        assert!(!state.pending_g_motion);
    }

    #[test]
    fn prompt_input_vim_find_motion_matches_legacy_cursor_semantics() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("abacadabra", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        assert_eq!(state.input.cursor, 2);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char(';')))
            .unwrap();
        assert_eq!(state.input.cursor, 4);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char(',')))
            .unwrap();
        assert_eq!(state.input.cursor, 2);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('t')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        assert_eq!(state.input.cursor, 4);

        state.input.cursor = state.input.text.chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('F')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        assert_eq!(state.input.cursor, 3);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('T')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('b')))
            .unwrap();
        assert_eq!(state.input.cursor, 2);
    }

    #[test]
    fn prompt_input_vim_find_motion_uses_grapheme_clusters() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("a🙂b🙂c", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('🙂')))
            .unwrap();

        assert_eq!(state.input.cursor, 1);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char(';')))
            .unwrap();
        assert_eq!(state.input.cursor, "a🙂b".chars().count());
    }

    #[test]
    fn prompt_input_vim_text_objects_reuse_poem_vim_ranges() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("say 你好 world", false);
        state.input.cursor = "say ".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('i')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "say  world");
        assert_eq!(state.vim_register, "你好");
        assert_eq!(state.input.cursor, "say ".chars().count());

        state.input = TextInputState::with_text(r#"say "quoted text" now"#, false);
        state.input.cursor = r#"say ""#.chars().count();
        state.mode = InputMode::Normal;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('i')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('"')))
            .unwrap();

        assert_eq!(state.input.text, r#"say "" now"#);
        assert_eq!(state.vim_register, "quoted text");
        assert_eq!(state.mode, InputMode::Insert);
    }

    #[test]
    fn prompt_input_vim_brackets_after_unicode_delete_only_the_selected_pair() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        for (text, cursor, expected, register) in [
            ("你(a)(b)", 2, "你()(b)", "a"),
            ("你好(a)(b)", 6, "你好(a)()", "b"),
            ("🙂(甲(乙)丙)", 4, "🙂(甲()丙)", "乙"),
        ] {
            let mut state = PromptInputStateV2::new(false);
            state.input = TextInputState::with_text(text, false);
            state.input.cursor = cursor;
            state.mode = InputMode::Normal;
            for key in ['d', 'i', '('] {
                state
                    .apply_key(&KeyEvent::plain(KeyCode::Char(key)))
                    .unwrap();
            }
            assert_eq!(state.input.text, expected);
            assert_eq!(state.vim_register, register);
        }
    }

    #[test]
    fn prompt_input_vim_text_object_around_word_includes_surrounding_space() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three", false);
        state.input.cursor = "one ".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        assert_eq!(state.pending_operator_text_object_inner, Some(false));
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "one three");
        assert_eq!(state.input.cursor, "one ".chars().count());
        assert_eq!(state.vim_register, "two ");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_text_object_around_quote_includes_delimiters() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text(r#"say "quoted text" now"#, false);
        state.input.cursor = r#"say "quoted"#.chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('"')))
            .unwrap();

        assert_eq!(state.input.text, r#"say "quoted text" now"#);
        assert_eq!(state.input.cursor, r#"say "#.chars().count());
        assert_eq!(state.vim_register, r#""quoted text""#);
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_text_object_nested_brackets_match_legacy_depth() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("call outer(inner(value), next) done", false);
        state.input.cursor = "call outer(inner(".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('i')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('(')))
            .unwrap();

        assert_eq!(state.input.text, "call outer(inner(), next) done");
        assert_eq!(state.input.cursor, "call outer(inner(".chars().count());
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "value");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_text_object_around_bracket_deletes_delimiters() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("call fn(arg) done", false);
        state.input.cursor = "call fn(a".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('b')))
            .unwrap();

        assert_eq!(state.input.text, "call fn done");
        assert_eq!(state.input.cursor, "call fn".chars().count());
        assert_eq!(state.vim_register, "(arg)");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_text_object_invalid_type_clears_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two", false);
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('i')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('x')))
            .unwrap();

        assert_eq!(state.input.text, "one two");
        assert_eq!(state.pending_operator, None);
        assert_eq!(state.pending_operator_text_object_inner, None);
        assert_eq!(state.pending_count, None);
    }

    #[test]
    fn prompt_input_vim_replace_replaces_one_grapheme_like_legacy_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("a🙂c", false);
        state.input.cursor = 1;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('r')))
            .unwrap();
        assert!(state.pending_replace);
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('x')))
            .unwrap();

        assert_eq!(state.input.text, "axc");
        assert_eq!(state.input.cursor, 1);
        assert!(!state.pending_replace);
    }

    #[test]
    fn prompt_input_vim_toggle_case_moves_after_toggled_grapheme() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("aB1", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('~')))
            .unwrap();
        assert_eq!(state.input.text, "AB1");
        assert_eq!(state.input.cursor, 1);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('~')))
            .unwrap();
        assert_eq!(state.input.text, "Ab1");
        assert_eq!(state.input.cursor, 2);
    }

    #[test]
    fn prompt_input_vim_join_line_matches_legacy_trim_and_cursor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\n   second\nthird", true);
        state.input.cursor = 2;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('J')))
            .unwrap();

        assert_eq!(state.input.text, "first second\nthird");
        assert_eq!(state.input.cursor, "first".chars().count());
    }

    #[test]
    fn prompt_input_vim_count_repeats_word_motion_and_delete() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three four", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        assert_eq!(state.pending_count, Some(3));
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();
        assert_eq!(state.input.cursor, "one two three ".chars().count());
        assert_eq!(state.pending_count, None);

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('x')))
            .unwrap();
        assert_eq!(state.input.text, "one two three ur");
        assert_eq!(state.input.cursor, "one two three ".chars().count());
    }

    #[test]
    fn prompt_input_vim_normal_backspace_and_delete_match_legacy_key_mapping() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut backspace = PromptInputStateV2::new(false);
        backspace.input = TextInputState::with_text("abcdef", false);
        backspace.input.cursor = 4;
        backspace.mode = InputMode::Normal;

        backspace
            .apply_key(&KeyEvent::plain(KeyCode::Backspace))
            .unwrap();
        assert_eq!(backspace.input.text, "abcdef");
        assert_eq!(backspace.input.cursor, 3);

        backspace
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        backspace
            .apply_key(&KeyEvent::plain(KeyCode::Backspace))
            .unwrap();
        assert_eq!(backspace.input.cursor, 1);

        let mut delete = PromptInputStateV2::new(false);
        delete.input = TextInputState::with_text("abcdef", false);
        delete.input.cursor = 1;
        delete.mode = InputMode::Normal;

        delete.apply_key(&KeyEvent::plain(KeyCode::Delete)).unwrap();
        assert_eq!(delete.input.text, "acdef");
        assert_eq!(
            delete.last_vim_change,
            Some(RecordedVimChange::DeleteGrapheme { count: 1 })
        );

        delete
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        delete.apply_key(&KeyEvent::plain(KeyCode::Delete)).unwrap();
        assert_eq!(delete.input.text, "acdef");
        assert_eq!(delete.pending_count, None);
    }

    #[test]
    fn prompt_input_vim_normal_idle_arrows_delegate_to_text_input_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut horizontal = PromptInputStateV2::new(false);
        horizontal.input = TextInputState::with_text("abcdef", false);
        horizontal.input.cursor = 3;
        horizontal.mode = InputMode::Normal;

        horizontal
            .apply_key(&KeyEvent::plain(KeyCode::Left))
            .unwrap();
        assert_eq!(horizontal.input.cursor, 2);
        horizontal
            .apply_key(&KeyEvent::plain(KeyCode::Right))
            .unwrap();
        assert_eq!(horizontal.input.cursor, 3);

        let mut vertical = PromptInputStateV2::new(true);
        vertical.set_input_columns(5);
        vertical.history = vec!["old prompt".to_string()];
        vertical.input = TextInputState::with_text("abcdef", true);
        vertical.input.cursor = "abcdef".chars().count();
        vertical.mode = InputMode::Normal;

        vertical.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(vertical.input.text, "abcdef");
        assert_eq!(vertical.input.cursor, 1);
        assert_eq!(vertical.history_index, None);

        vertical.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();
        assert_eq!(vertical.input.cursor, "abcdef".chars().count());
        assert_eq!(vertical.history_index, None);

        vertical.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        vertical.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(vertical.input.text, "old prompt");
        assert_eq!(vertical.history_index, Some(0));
    }

    #[test]
    fn prompt_input_vim_count_and_operator_arrows_map_to_vim_motions_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut counted = PromptInputStateV2::new(true);
        counted.input = TextInputState::with_text("one\ntwo\nthree", true);
        counted.input.cursor = "one\ntwo\nthr".chars().count();
        counted.mode = InputMode::Normal;

        counted
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        counted.apply_key(&KeyEvent::plain(KeyCode::Up)).unwrap();
        assert_eq!(counted.input.cursor, "one".chars().count());
        assert_eq!(counted.pending_count, None);

        counted
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        counted.apply_key(&KeyEvent::plain(KeyCode::Right)).unwrap();
        assert_eq!(counted.input.cursor, "one\nt".chars().count());

        let mut operator = PromptInputStateV2::new(true);
        operator.input = TextInputState::with_text("one\ntwo\nthree", true);
        operator.input.cursor = "one\n".chars().count();
        operator.mode = InputMode::Normal;

        operator
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        operator.apply_key(&KeyEvent::plain(KeyCode::Down)).unwrap();

        assert_eq!(operator.input.text, "one");
        assert_eq!(operator.input.cursor, "one".chars().count() - 1);
        assert_eq!(operator.vim_register, "\ntwo\nthree\n");
        assert!(operator.vim_register_linewise);
        assert_eq!(
            operator.last_vim_change,
            Some(RecordedVimChange::Operator {
                op: VimOperator::Delete,
                motion: "j".to_string(),
                count: 1
            })
        );
    }

    #[test]
    fn prompt_input_vim_backspace_delete_in_pending_states_match_legacy_mapping() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut operator_backspace = PromptInputStateV2::new(false);
        operator_backspace.input = TextInputState::with_text("abcdef", false);
        operator_backspace.input.cursor = 3;
        operator_backspace.mode = InputMode::Normal;

        operator_backspace
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        operator_backspace
            .apply_key(&KeyEvent::plain(KeyCode::Backspace))
            .unwrap();

        assert_eq!(operator_backspace.input.text, "abdef");
        assert_eq!(operator_backspace.input.cursor, 2);
        assert_eq!(operator_backspace.vim_register, "c");
        assert_eq!(
            operator_backspace.last_vim_change,
            Some(RecordedVimChange::Operator {
                op: VimOperator::Delete,
                motion: "h".to_string(),
                count: 1
            })
        );

        let mut operator_delete = PromptInputStateV2::new(false);
        operator_delete.input = TextInputState::with_text("abcdef", false);
        operator_delete.input.cursor = 1;
        operator_delete.mode = InputMode::Normal;

        operator_delete
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        operator_delete
            .apply_key(&KeyEvent::plain(KeyCode::Delete))
            .unwrap();

        assert_eq!(operator_delete.input.text, "abcdef");
        assert_eq!(operator_delete.pending_operator, None);
        assert_eq!(operator_delete.vim_register, "");

        let mut replace_backspace = PromptInputStateV2::new(false);
        replace_backspace.input = TextInputState::with_text("abc", false);
        replace_backspace.input.cursor = 1;
        replace_backspace.mode = InputMode::Normal;

        replace_backspace
            .apply_key(&KeyEvent::plain(KeyCode::Char('r')))
            .unwrap();
        replace_backspace
            .apply_key(&KeyEvent::plain(KeyCode::Backspace))
            .unwrap();

        assert_eq!(replace_backspace.input.text, "abc");
        assert!(!replace_backspace.pending_replace);
        assert_eq!(replace_backspace.last_vim_change, None);
    }

    #[test]
    fn prompt_input_vim_count_applies_to_find_replace_join_and_goto() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("a b a b a\nline2\n  line3\nline4", true);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        assert_eq!(state.input.cursor, "a b a b a".chars().count() - 1);

        state.input.cursor = 0;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();
        assert_eq!(state.input.cursor, "a b a b a\nline2\n".chars().count());

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('J')))
            .unwrap();
        assert_eq!(state.input.text, "a b a b a\nline2\n  line3 line4");
        assert_eq!(
            state.input.cursor,
            "a b a b a\nline2\n  line3".chars().count()
        );

        state.input.set_text_and_cursor("abcd", 1);
        state.mode = InputMode::Normal;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('r')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        assert_eq!(state.input.text, "aXXd");
        assert_eq!(state.input.cursor, 2);
    }

    #[test]
    fn prompt_input_vim_line_operator_yank_sets_linewise_register() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        assert_eq!(state.pending_operator, Some(VimOperator::Yank));
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nthird");
        assert_eq!(state.input.cursor, "first\n".chars().count());
        assert_eq!(state.vim_register, "second\n");
        assert!(state.vim_register_linewise);
        assert_eq!(state.pending_operator, None);
    }

    #[test]
    fn prompt_input_vim_line_operator_delete_removes_counted_lines() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird\nfourth", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();

        assert_eq!(state.input.text, "first\nfourth");
        assert_eq!(state.input.cursor, "first\n".chars().count());
        assert_eq!(state.vim_register, "second\nthird\n");
        assert!(state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_line_operator_delete_last_line_removes_preceding_newline() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nsecond\nth".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.input.cursor, "first\nsecon".chars().count());
        assert_eq!(state.vim_register, "third\n");
        assert!(state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_line_operator_change_replaces_lines_with_empty_insert_line() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird\nfourth", true);
        state.input.cursor = "first\nsec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();

        assert_eq!(state.input.text, "first\n\nfourth");
        assert_eq!(state.input.cursor, "first\n".chars().count());
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "second\nthird\n");
        assert!(state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_line_operator_change_single_line_clears_input() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("only line", false);
        state.input.cursor = 3;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();

        assert_eq!(state.input.text, "");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "only line\n");
        assert!(state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_line_operator_invalid_second_key_clears_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond", true);
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('z')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.pending_operator, None);
        assert_eq!(state.pending_count, None);
        assert_eq!(state.pending_operator_motion_count, None);
    }

    #[test]
    fn prompt_input_vim_operator_motion_delete_word_sets_charwise_register() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "two three");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.vim_register, "one ");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_motion_change_word_uses_legacy_cw_range() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, " two three");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "one");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_motion_yank_to_line_end_is_inclusive() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('$')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nthird");
        assert_eq!(state.input.cursor, "first\nse".chars().count());
        assert_eq!(state.vim_register, "cond\n");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_motion_count_after_operator_multiplies_count() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three four", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        assert_eq!(state.pending_operator_motion_count, Some(2));
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "three four");
        assert_eq!(state.vim_register, "one two ");
        assert!(!state.vim_register_linewise);
        assert_eq!(state.pending_operator_motion_count, None);
    }

    #[test]
    fn prompt_input_vim_operator_motion_outer_count_multiplies_motion_count() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("one two three four five", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "five");
        assert_eq!(state.vim_register, "one two three four ");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_motion_g_and_gg_are_linewise() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut delete_to_end = PromptInputStateV2::new(true);
        delete_to_end.input = TextInputState::with_text("first\nsecond\nthird\nfourth", true);
        delete_to_end.input.cursor = "first\nse".chars().count();
        delete_to_end.mode = InputMode::Normal;

        delete_to_end
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        delete_to_end
            .apply_key(&KeyEvent::plain(KeyCode::Char('G')))
            .unwrap();

        assert_eq!(delete_to_end.input.text, "first\nse");
        assert_eq!(delete_to_end.input.cursor, "first\ns".chars().count());
        assert_eq!(delete_to_end.vim_register, "cond\nthird\nfourth\n");
        assert!(delete_to_end.vim_register_linewise);

        let mut yank_to_start = PromptInputStateV2::new(true);
        yank_to_start.input = TextInputState::with_text("first\nsecond\nthird\nfourth", true);
        yank_to_start.input.cursor = "first\nsecond\nth".chars().count();
        yank_to_start.mode = InputMode::Normal;

        yank_to_start
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        yank_to_start
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();
        assert!(yank_to_start.pending_operator_g_motion);
        yank_to_start
            .apply_key(&KeyEvent::plain(KeyCode::Char('g')))
            .unwrap();

        assert_eq!(yank_to_start.input.text, "first\nsecond\nthird\nfourth");
        assert_eq!(yank_to_start.input.cursor, 0);
        assert_eq!(yank_to_start.vim_register, "first\nsecond\nthird\n");
        assert!(yank_to_start.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_motion_image_ref_range_snaps_to_whole_chip() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("look [Image #9] now", true);
        state.input.cursor = "look ".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();

        assert_eq!(state.input.text, "look  now");
        assert_eq!(state.vim_register, "[Image #9]");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_find_delete_includes_target_grapheme() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("abc def ghi", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        assert_eq!(
            state.pending_operator_find_motion,
            Some(FindMotion::ForwardTo)
        );
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();

        assert_eq!(state.input.text, "ef ghi");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.vim_register, "abc d");
        assert!(!state.vim_register_linewise);
        assert_eq!(
            state.last_find_motion,
            Some((FindMotion::ForwardTo, "d".to_string()))
        );
    }

    #[test]
    fn prompt_input_vim_operator_find_change_till_target_enters_insert() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("alpha,beta,gamma", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('t')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char(',')))
            .unwrap();

        assert_eq!(state.input.text, ",beta,gamma");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "alpha");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_find_backward_yanks_inclusive_range() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("abc def ghi", false);
        state.input.cursor = "abc def gh".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('F')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();

        assert_eq!(state.input.text, "abc def ghi");
        assert_eq!(state.input.cursor, "abc ".chars().count());
        assert_eq!(state.vim_register, "def ghi");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_operator_find_count_reaches_nth_match() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("a-b-c-d", false);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('-')))
            .unwrap();

        assert_eq!(state.input.text, "c-d");
        assert_eq!(state.vim_register, "a-b-");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_linewise_register_paste_after_current_line() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state.input.cursor = 0;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('p')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nsecond\nthird");
        assert_eq!(state.input.cursor, "first\n".chars().count());
    }

    #[test]
    fn prompt_input_vim_linewise_register_paste_before_current_line_with_count() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('y')))
            .unwrap();
        state.input.cursor = "first\nsecond\nth".chars().count();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('P')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nsecond\nsecond\nthird");
        assert_eq!(state.input.cursor, "first\nsecond\n".chars().count());
    }

    #[test]
    fn prompt_input_vim_y_yanks_counted_lines_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = 0;
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('Y')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nthird");
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.vim_register, "first\nsecond\n");
        assert!(state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_d_deletes_to_logical_line_end() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('D')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsethird");
        assert_eq!(state.input.cursor, "first\nse".chars().count());
        assert_eq!(state.vim_register, "cond\n");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_c_deletes_to_logical_line_end_and_enters_insert() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nse".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('C')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsethird");
        assert_eq!(state.input.cursor, "first\nse".chars().count());
        assert_eq!(state.mode, InputMode::Insert);
        assert_eq!(state.vim_register, "cond\n");
        assert!(!state.vim_register_linewise);
    }

    #[test]
    fn prompt_input_vim_open_line_above_and_below_match_legacy_offsets() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nsec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('o')))
            .unwrap();
        assert_eq!(state.input.text, "first\nsecond\n\nthird");
        assert_eq!(state.input.cursor, "first\nsecond\n".chars().count());
        assert_eq!(state.mode, InputMode::Insert);

        state.mode = InputMode::Normal;
        state
            .input
            .set_text_and_cursor("first\nsecond\nthird", "first\nsec".chars().count());
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('O')))
            .unwrap();
        assert_eq!(state.input.text, "first\n\nsecond\nthird");
        assert_eq!(state.input.cursor, "first\n".chars().count());
        assert_eq!(state.mode, InputMode::Insert);
    }

    #[test]
    fn prompt_input_vim_indent_indents_current_line_and_moves_to_first_non_blank() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird", true);
        state.input.cursor = "first\nsec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        assert_eq!(state.pending_indent_dir, Some('>'));
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();

        assert_eq!(state.input.text, "first\n  second\nthird");
        assert_eq!(state.input.cursor, "first\n  ".chars().count());
        assert_eq!(state.pending_indent_dir, None);
    }

    #[test]
    fn prompt_input_vim_indent_count_affects_multiple_lines() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond\nthird\nfourth", true);
        state.input.cursor = "first\nsec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();

        assert_eq!(state.input.text, "first\n  second\n  third\n  fourth");
        assert_eq!(state.input.cursor, "first\n  ".chars().count());
    }

    #[test]
    fn prompt_input_vim_outdent_removes_up_to_two_leading_whitespace_chars() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\n second\n\tthird\n    fourth", true);
        state.input.cursor = "first\n se".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('3')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('<')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('<')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond\nthird\n  fourth");
        assert_eq!(state.input.cursor, "first\n".chars().count());
    }

    #[test]
    fn prompt_input_vim_indent_invalid_second_key_clears_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(true);
        state.input = TextInputState::with_text("first\nsecond", true);
        state.input.cursor = "first\nsec".chars().count();
        state.mode = InputMode::Normal;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('x')))
            .unwrap();

        assert_eq!(state.input.text, "first\nsecond");
        assert_eq!(state.pending_indent_dir, None);
        assert_eq!(state.pending_count, None);
    }

    #[test]
    fn prompt_input_vim_dot_repeats_delete_grapheme_and_replace() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut delete = PromptInputStateV2::new(false);
        delete.input = TextInputState::with_text("abcdef", false);
        delete.input.cursor = 1;
        delete.mode = InputMode::Normal;

        delete
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        delete
            .apply_key(&KeyEvent::plain(KeyCode::Char('x')))
            .unwrap();
        assert_eq!(delete.input.text, "adef");
        delete
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(delete.input.text, "af");
        assert_eq!(
            delete.last_vim_change,
            Some(RecordedVimChange::DeleteGrapheme { count: 2 })
        );

        let mut replace = PromptInputStateV2::new(false);
        replace.input = TextInputState::with_text("abcdef", false);
        replace.input.cursor = 1;
        replace.mode = InputMode::Normal;
        replace
            .apply_key(&KeyEvent::plain(KeyCode::Char('2')))
            .unwrap();
        replace
            .apply_key(&KeyEvent::plain(KeyCode::Char('r')))
            .unwrap();
        replace
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        assert_eq!(replace.input.text, "aXXdef");
        replace.input.cursor = 3;
        replace
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(replace.input.text, "aXXXXf");
    }

    #[test]
    fn prompt_input_vim_dot_repeats_inserted_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("ab", false);
        state.input.cursor = 1;
        state.mode = InputMode::Insert;

        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('Y')))
            .unwrap();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape)).unwrap();

        assert_eq!(state.input.text, "aXYb");
        assert_eq!(
            state.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "XY".to_string()
            })
        );

        state.input.cursor = state.input.text.chars().count();
        state.mode = InputMode::Normal;
        state
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();

        assert_eq!(state.input.text, "aXYbXY");
    }

    #[test]
    fn prompt_input_vim_dot_records_insert_from_normal_insert_entry_points() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut insert = PromptInputStateV2::new(false);
        insert.input = TextInputState::with_text("ab", false);
        insert.input.cursor = 1;
        insert.mode = InputMode::Normal;

        insert
            .apply_key(&KeyEvent::plain(KeyCode::Char('i')))
            .unwrap();
        insert
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        insert
            .apply_key(&KeyEvent::plain(KeyCode::Char('Y')))
            .unwrap();
        insert.apply_key(&KeyEvent::plain(KeyCode::Escape)).unwrap();

        assert_eq!(insert.input.text, "aXYb");
        assert_eq!(
            insert.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "XY".to_string()
            })
        );

        insert.input.cursor = insert.input.text.chars().count();
        insert
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(insert.input.text, "aXYbXY");

        let mut append = PromptInputStateV2::new(false);
        append.input = TextInputState::with_text("ab", false);
        append.input.cursor = 0;
        append.mode = InputMode::Normal;

        append
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        append
            .apply_key(&KeyEvent::plain(KeyCode::Char('!')))
            .unwrap();
        append.apply_key(&KeyEvent::plain(KeyCode::Escape)).unwrap();

        assert_eq!(append.input.text, "a!b");
        assert_eq!(
            append.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "!".to_string()
            })
        );

        append.input.cursor = append.input.text.chars().count();
        append
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(append.input.text, "a!b!");
    }

    #[test]
    fn prompt_input_vim_dot_records_insert_from_line_insert_entry_points() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut insert_line = PromptInputStateV2::new(true);
        insert_line.input = TextInputState::with_text("  alpha\nbeta", true);
        insert_line.input.cursor = "  alp".chars().count();
        insert_line.mode = InputMode::Normal;

        insert_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('I')))
            .unwrap();
        insert_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        insert_line
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(insert_line.input.text, "  >alpha\nbeta");
        assert_eq!(
            insert_line.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: ">".to_string()
            })
        );

        insert_line.input.cursor = "  >alpha\n".chars().count();
        insert_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(insert_line.input.text, "  >alpha\n>beta");

        let mut append_line = PromptInputStateV2::new(true);
        append_line.input = TextInputState::with_text("alpha\nbeta", true);
        append_line.input.cursor = "al".chars().count();
        append_line.mode = InputMode::Normal;

        append_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('A')))
            .unwrap();
        append_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('!')))
            .unwrap();
        append_line
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(append_line.input.text, "alpha!\nbeta");
        assert_eq!(
            append_line.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "!".to_string()
            })
        );

        append_line.input.cursor = append_line.input.text.chars().count();
        append_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(append_line.input.text, "alpha!\nbeta!");
    }

    #[test]
    fn prompt_input_vim_dot_insert_overrides_open_line_and_change_entry_points() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut open_below = PromptInputStateV2::new(true);
        open_below.input = TextInputState::with_text("one\ntwo", true);
        open_below.input.cursor = 0;
        open_below.mode = InputMode::Normal;

        open_below
            .apply_key(&KeyEvent::plain(KeyCode::Char('o')))
            .unwrap();
        open_below
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        open_below
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(open_below.input.text, "one\nX\ntwo");
        assert_eq!(
            open_below.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "X".to_string()
            })
        );

        open_below.input.cursor = open_below.input.text.chars().count();
        open_below
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(open_below.input.text, "one\nX\ntwoX");

        let mut open_above = PromptInputStateV2::new(true);
        open_above.input = TextInputState::with_text("one\ntwo", true);
        open_above.input.cursor = "one\n".chars().count();
        open_above.mode = InputMode::Normal;

        open_above
            .apply_key(&KeyEvent::plain(KeyCode::Char('O')))
            .unwrap();
        open_above
            .apply_key(&KeyEvent::plain(KeyCode::Char('Y')))
            .unwrap();
        open_above
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(open_above.input.text, "one\nY\ntwo");
        assert_eq!(
            open_above.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "Y".to_string()
            })
        );

        open_above.input.cursor = open_above.input.text.chars().count();
        open_above
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(open_above.input.text, "one\nY\ntwoY");

        let mut change_word = PromptInputStateV2::new(false);
        change_word.input = TextInputState::with_text("one two three", false);
        change_word.input.cursor = "one ".chars().count();
        change_word.mode = InputMode::Normal;

        change_word
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        change_word
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();
        change_word
            .apply_key(&KeyEvent::plain(KeyCode::Char('X')))
            .unwrap();
        change_word
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(change_word.input.text, "one X three");
        assert_eq!(
            change_word.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "X".to_string()
            })
        );

        change_word.input.cursor = change_word.input.text.chars().count();
        change_word
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(change_word.input.text, "one X threeX");

        let mut change_line = PromptInputStateV2::new(true);
        change_line.input = TextInputState::with_text("one\ntwo\nthree", true);
        change_line.input.cursor = "one\n".chars().count();
        change_line.mode = InputMode::Normal;

        change_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        change_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('c')))
            .unwrap();
        change_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('Z')))
            .unwrap();
        change_line
            .apply_key(&KeyEvent::plain(KeyCode::Escape))
            .unwrap();

        assert_eq!(change_line.input.text, "one\nZ\nthree");
        assert_eq!(
            change_line.last_vim_change,
            Some(RecordedVimChange::Insert {
                text: "Z".to_string()
            })
        );

        change_line.input.cursor = change_line.input.text.chars().count();
        change_line
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(change_line.input.text, "one\nZ\nthreeZ");
    }

    #[test]
    fn prompt_input_vim_dot_repeats_operator_motion_find_and_text_object() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut motion = PromptInputStateV2::new(false);
        motion.input = TextInputState::with_text("one two three four", false);
        motion.input.cursor = 0;
        motion.mode = InputMode::Normal;
        motion
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        motion
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();
        assert_eq!(motion.input.text, "two three four");
        motion
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(motion.input.text, "three four");

        let mut find = PromptInputStateV2::new(false);
        find.input = TextInputState::with_text("a-b-c-d", false);
        find.input.cursor = 0;
        find.mode = InputMode::Normal;
        find.apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        find.apply_key(&KeyEvent::plain(KeyCode::Char('f')))
            .unwrap();
        find.apply_key(&KeyEvent::plain(KeyCode::Char('-')))
            .unwrap();
        assert_eq!(find.input.text, "b-c-d");
        find.apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(find.input.text, "c-d");

        let mut text_object = PromptInputStateV2::new(false);
        text_object.input = TextInputState::with_text("one two three", false);
        text_object.input.cursor = "one ".chars().count();
        text_object.mode = InputMode::Normal;
        text_object
            .apply_key(&KeyEvent::plain(KeyCode::Char('d')))
            .unwrap();
        text_object
            .apply_key(&KeyEvent::plain(KeyCode::Char('a')))
            .unwrap();
        text_object
            .apply_key(&KeyEvent::plain(KeyCode::Char('w')))
            .unwrap();
        assert_eq!(text_object.input.text, "one three");
        text_object
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(text_object.input.text, "one");
    }

    #[test]
    fn prompt_input_vim_dot_repeats_indent_join_and_open_line() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut indent = PromptInputStateV2::new(true);
        indent.input = TextInputState::with_text("first\nsecond\nthird", true);
        indent.input.cursor = 0;
        indent.mode = InputMode::Normal;
        indent
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        indent
            .apply_key(&KeyEvent::plain(KeyCode::Char('>')))
            .unwrap();
        assert_eq!(indent.input.text, "  first\nsecond\nthird");
        indent.input.cursor = "  first\n".chars().count();
        indent
            .apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(indent.input.text, "  first\n  second\nthird");

        let mut join = PromptInputStateV2::new(true);
        join.input = TextInputState::with_text("one\n two\nthree", true);
        join.input.cursor = 0;
        join.mode = InputMode::Normal;
        join.apply_key(&KeyEvent::plain(KeyCode::Char('J')))
            .unwrap();
        assert_eq!(join.input.text, "one two\nthree");
        join.apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(join.input.text, "one two three");

        let mut open = PromptInputStateV2::new(true);
        open.input = TextInputState::with_text("one\ntwo", true);
        open.input.cursor = 0;
        open.mode = InputMode::Normal;
        open.apply_key(&KeyEvent::plain(KeyCode::Char('o')))
            .unwrap();
        assert_eq!(open.input.text, "one\n\ntwo");
        open.mode = InputMode::Normal;
        open.input.cursor = "one\n".chars().count();
        open.apply_key(&KeyEvent::plain(KeyCode::Char('.')))
            .unwrap();
        assert_eq!(open.input.text, "one\n\n\ntwo");
        assert_eq!(open.mode, InputMode::Insert);
    }

    #[test]
    fn prompt_input_alt_d_reaches_text_input_word_delete() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("hello world foo", false);
        state.input.cursor = "hello ".chars().count();

        state
            .apply_key(&KeyEvent {
                code: KeyCode::Char('d'),
                modifiers: crate::KeyModifiers {
                    ctrl: false,
                    alt: true,
                    shift: false,
                },
                raw: String::new(),
            })
            .unwrap();

        assert_eq!(state.input.text, "hello  foo");
        assert_eq!(state.input.cursor, "hello ".chars().count());
    }

    #[test]
    fn prompt_input_empty_ctrl_d_requires_double_press_to_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        let ctrl_d = KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        };

        let first = state.apply_key(&ctrl_d).unwrap();
        assert_eq!(first, PromptInputActionV2::Changed);
        assert_eq!(state.pending_exit_message_key(), Some("Ctrl-D"));
        assert!(state.input.text.is_empty());

        let second = state.apply_key(&ctrl_d).unwrap();
        assert_eq!(second, PromptInputActionV2::Cancelled);
        assert_eq!(state.pending_exit_message_key(), None);
    }

    #[test]
    fn prompt_input_non_empty_ctrl_d_deletes_forward_without_exit_prompt() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.input = TextInputState::with_text("abc", false);
        state.input.cursor = 1;

        let action = state
            .apply_key(&KeyEvent {
                code: KeyCode::Char('d'),
                modifiers: crate::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            })
            .unwrap();

        assert_eq!(action, PromptInputActionV2::Changed);
        assert_eq!(state.input.text, "ac");
        assert_eq!(state.input.cursor, 1);
        assert_eq!(state.pending_exit_message_key(), None);
    }

    #[test]
    fn prompt_input_ctrl_c_clears_non_empty_input_before_exit_flow() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.history = vec!["old".to_string()];
        state.history_index = Some(0);
        state.input = TextInputState::with_text("draft", false);

        let ctrl_c = KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        };

        let clear = state.apply_key(&ctrl_c).unwrap();
        assert_eq!(clear, PromptInputActionV2::Changed);
        assert!(state.input.text.is_empty());
        assert_eq!(state.input.cursor, 0);
        assert_eq!(state.history_index, None);
        assert_eq!(state.pending_exit_message_key(), None);

        let first_exit_press = state.apply_key(&ctrl_c).unwrap();
        assert_eq!(first_exit_press, PromptInputActionV2::Changed);
        assert_eq!(state.pending_exit_message_key(), Some("Ctrl-C"));

        let second_exit_press = state.apply_key(&ctrl_c).unwrap();
        assert_eq!(second_exit_press, PromptInputActionV2::Cancelled);
    }

    #[test]
    fn prompt_input_typing_clears_pending_exit_message() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state
            .apply_key(&KeyEvent {
                code: KeyCode::Char('d'),
                modifiers: crate::KeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                raw: String::new(),
            })
            .unwrap();
        assert_eq!(state.pending_exit_message_key(), Some("Ctrl-D"));

        state.apply_key(&KeyEvent::char('x')).unwrap();

        assert_eq!(state.input.text, "x");
        assert_eq!(state.pending_exit_message_key(), None);
    }

    #[test]
    fn input_with_line_numbers() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let input = TextInputState::with_text("line1\nline2\nline3", true);
        let node = render_input_with_line_numbers(&input, "placeholder");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("1 │"));
        assert!(output.contains("2 │"));
        assert!(output.contains("3 │"));
    }

    #[test]
    fn suggestion_provider_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        assert!(!provider.commands.is_empty());
    }

    #[test]
    fn suggestion_provider_command_suggestions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        let history = vec![];
        let suggestions = provider.get_suggestions("/he", &history);
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().any(|s| s.value == "/help"));
    }

    #[test]
    fn suggestion_provider_history_suggestions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        let history = vec![
            "hello world".to_string(),
            "help me".to_string(),
            "foo bar".to_string(),
        ];
        let suggestions = provider.get_suggestions("hel", &history);
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().any(|s| s.value == "hello world"));
        assert!(suggestions.iter().any(|s| s.value == "help me"));
    }

    #[test]
    fn suggestion_provider_empty_input() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        let history = vec!["last command".to_string()];
        let suggestions = provider.get_suggestions("", &history);
        assert!(!suggestions.is_empty());
    }

    #[test]
    fn suggestion_provider_matches_command_prefix_without_help_alias() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        let history = vec![];
        let suggestions = provider.get_suggestions("/h", &history);
        // TS /help has no h alias; /h still completes by command-name prefix.
        assert!(suggestions.iter().any(|s| s.value == "/help"));
    }

    #[test]
    fn suggestion_provider_uses_ts_clear_aliases() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let provider = SuggestionProvider::new();
        let history = vec![];

        let reset = provider.get_suggestions("/res", &history);
        assert!(reset.iter().any(|s| s.value == "/clear"));

        let new = provider.get_suggestions("/new", &history);
        assert!(new.iter().any(|s| s.value == "/clear"));

        let cls = provider.get_suggestions("/cls", &history);
        assert!(!cls.iter().any(|s| s.value == "/clear"));
    }

    #[test]
    fn suggestion_entry_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let entry = CommandEntry::new("test", "A test command").with_alias("t");
        assert_eq!(entry.name, "test");
        assert_eq!(entry.description, "A test command");
        assert_eq!(entry.aliases, vec!["t"]);
    }

    #[test]
    fn input_suggestion_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let suggestion = InputSuggestion::new("label", "value", SuggestionSource::History)
            .with_description("desc")
            .with_score(100);
        assert_eq!(suggestion.label, "label");
        assert_eq!(suggestion.value, "value");
        assert_eq!(suggestion.source, SuggestionSource::History);
        assert_eq!(suggestion.description, Some("desc".to_string()));
        assert_eq!(suggestion.score, 100);
    }

    #[test]
    fn input_suggestion_source_icon() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            InputSuggestion::new("", "", SuggestionSource::History).source_icon(),
            '↻'
        );
        assert_eq!(
            InputSuggestion::new("", "", SuggestionSource::Command).source_icon(),
            '/'
        );
        assert_eq!(
            InputSuggestion::new("", "", SuggestionSource::FilePath).source_icon(),
            '📁'
        );
    }

    #[test]
    fn fuzzy_match_test() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(fuzzy_match("he", "help") > 0);
        assert!(fuzzy_match("he", "hello") > 0);
        assert!(fuzzy_match("he", "world") == 0);
        assert!(fuzzy_match("hlp", "help") > 0); // fuzzy
    }

    #[test]
    fn suggestion_provider_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let suggestions = vec![
            InputSuggestion::new("test1", "value1", SuggestionSource::History),
            InputSuggestion::new("test2", "value2", SuggestionSource::Command)
                .with_description("desc"),
        ];
        let node = SuggestionProvider::render_suggestions(&suggestions, Some(0));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("test1"));
        assert!(output.contains("test2"));
        assert!(output.contains("desc"));
    }

    #[test]
    fn suggestion_provider_render_truncates_wide_text_without_breaking_layout() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let suggestions = vec![
            InputSuggestion::new(
                "路径/路径/路径/路径/路径/路径/路径/路径/路径/路径",
                "value1",
                SuggestionSource::History,
            )
            .with_description("说明说明说明说明说明说明说明说明说明说明说明说明说明说明"),
        ];
        let node = SuggestionProvider::render_suggestions(&suggestions, Some(0));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let output = renderer.render(&node);

        assert!(output.contains("\x1b["));
        assert!(output.contains("…"));
        assert!(output.contains("↻"));
    }

    // ── Queued Commands Tests ──

    #[test]
    fn queued_command_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmd = QueuedCommand::new("test command", "user");
        assert_eq!(cmd.text, "test command");
        assert_eq!(cmd.source, "user");
        assert_eq!(cmd.mode, None);
    }

    #[test]
    fn queued_command_with_mode_marks_task_notification() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmd =
            QueuedCommand::new("<task_notification />", "task").with_mode("task-notification");

        assert!(cmd.is_task_notification());
        assert_eq!(cmd.mode.as_deref(), Some("task-notification"));
    }

    #[test]
    fn queued_command_preview_filters_idle_notifications() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let commands = vec![
            QueuedCommand::new(r#"{"type":"idle_notification","reason":"done"}"#, "task"),
            QueuedCommand::new("visible", "user"),
            QueuedCommand::new(r#"{"reason":"done","type":"idle_notification"}"#, "task"),
        ];

        let processed = process_queued_commands_for_preview(&commands);

        assert_eq!(processed.len(), 1);
        assert_eq!(processed[0].text, "visible");
    }

    #[test]
    fn queued_command_preview_keeps_three_task_notifications() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let commands = vec![
            QueuedCommand::new("run tests", "user"),
            QueuedCommand::new("task 1", "task").with_mode("task-notification"),
            QueuedCommand::new("task 2", "task").with_mode("task-notification"),
            QueuedCommand::new("task 3", "task").with_mode("task-notification"),
        ];

        let processed = process_queued_commands_for_preview(&commands);
        let texts: Vec<&str> = processed
            .iter()
            .map(|command| command.text.as_str())
            .collect();

        assert_eq!(texts, vec!["run tests", "task 1", "task 2", "task 3"]);
    }

    #[test]
    fn queued_command_preview_collapses_extra_task_notifications() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let commands = vec![
            QueuedCommand::new("user command", "user"),
            QueuedCommand::new("task 1", "task").with_mode("task-notification"),
            QueuedCommand::new("task 2", "task").with_mode("task-notification"),
            QueuedCommand::new("task 3", "task").with_mode("task-notification"),
            QueuedCommand::new("task 4", "task").with_mode("task-notification"),
        ];

        let processed = process_queued_commands_for_preview(&commands);
        let texts: Vec<&str> = processed
            .iter()
            .map(|command| command.text.as_str())
            .collect();

        assert_eq!(texts.len(), 4);
        assert_eq!(texts[0], "user command");
        assert_eq!(texts[1], "task 1");
        assert_eq!(texts[2], "task 2");
        assert_eq!(
            texts[3],
            "<task_notification>\n<summary>+2 more tasks completed</summary>\n<status>completed</status>\n</task_notification>"
        );
        assert!(processed[3].is_task_notification());
    }

    #[test]
    fn prompt_input_enqueue_dequeue() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        assert_eq!(state.queue_len(), 0);

        state.enqueue("cmd1", "user");
        state.enqueue("cmd2", "paste");
        assert_eq!(state.queue_len(), 2);

        let first = state.dequeue().unwrap();
        assert_eq!(first.text, "cmd1");
        assert_eq!(state.queue_len(), 1);

        let second = state.dequeue().unwrap();
        assert_eq!(second.text, "cmd2");
        assert_eq!(state.queue_len(), 0);

        assert!(state.dequeue().is_none());
    }

    #[test]
    fn prompt_input_clear_queue() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PromptInputStateV2::new(false);
        state.enqueue("cmd1", "user");
        state.enqueue("cmd2", "user");
        assert_eq!(state.queue_len(), 2);

        state.clear_queue();
        assert_eq!(state.queue_len(), 0);
    }

    #[test]
    fn file_path_suggestions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut provider = SuggestionProvider::new();
        provider.add_recent_file("src/main.rs");
        provider.add_recent_file("src/lib.rs");
        provider.add_recent_file("Cargo.toml");

        let suggestions = provider.get_suggestions("src/", &[]);
        assert!(suggestions.iter().any(|s| s.value.contains("main.rs")));
        assert!(suggestions.iter().any(|s| s.value.contains("lib.rs")));
    }

    #[test]
    fn command_entry_aliases() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let entry = CommandEntry::new("help", "Show help").with_alias("h");
        assert_eq!(entry.aliases.len(), 1);
        assert_eq!(entry.aliases[0], "h");
    }
}
