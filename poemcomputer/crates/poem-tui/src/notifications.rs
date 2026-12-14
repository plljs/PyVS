//! 通知系统。
//!
//! 提供通知状态管理、自动消失、严重性级别和堆叠显示。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 终端通知默认标题。
pub const TERMINAL_NOTIFICATION_DEFAULT_TITLE: &str = "Poem Code";

/// ASCII BEL，旧版 terminal_bell 通道直接写入该字节。
pub const TERMINAL_BEL: &str = "\x07";

const ESC: &str = "\x1b";
const OSC_PREFIX: &str = "\x1b]";
const ST: &str = "\x1b\\";
const SEP: &str = ";";

/// 终端通知协议目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalNotificationTarget {
    /// iTerm2 OSC 9 通知。
    ITerm2,
    /// Kitty notification OSC。
    Kitty,
    /// Ghostty notification OSC。
    Ghostty,
    /// 原始 BEL。
    Bell,
}

/// 旧版通知配置通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationChannel {
    /// 自动根据终端环境选择。
    Auto,
    /// iTerm2 OSC 通知。
    ITerm2,
    /// iTerm2 OSC 通知并额外响铃。
    ITerm2WithBell,
    /// Kitty OSC 通知。
    Kitty,
    /// Ghostty OSC 通知。
    Ghostty,
    /// 只响铃。
    TerminalBell,
    /// 禁用通知。
    NotificationsDisabled,
    /// 未知配置值。
    Unknown,
}

impl NotificationChannel {
    /// 按旧版配置字符串解析通知通道。
    pub fn parse(value: &str) -> Self {
        match value {
            "auto" => Self::Auto,
            "iterm2" => Self::ITerm2,
            "iterm2_with_bell" => Self::ITerm2WithBell,
            "kitty" => Self::Kitty,
            "ghostty" => Self::Ghostty,
            "terminal_bell" => Self::TerminalBell,
            "notifications_disabled" => Self::NotificationsDisabled,
            _ => Self::Unknown,
        }
    }
}

/// 旧版终端环境名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationTerminal {
    /// Apple Terminal。
    AppleTerminal,
    /// iTerm.app。
    ITermApp,
    /// Kitty。
    Kitty,
    /// Ghostty。
    Ghostty,
    /// 其他终端。
    Other,
}

impl NotificationTerminal {
    /// 按旧版 `env.terminal` 字符串解析终端类型。
    pub fn parse(value: &str) -> Self {
        match value {
            "Apple_Terminal" => Self::AppleTerminal,
            "iTerm.app" => Self::ITermApp,
            "kitty" => Self::Kitty,
            "ghostty" => Self::Ghostty,
            _ => Self::Other,
        }
    }
}

/// 通知 method_used 标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationMethod {
    /// iTerm2 通知。
    ITerm2,
    /// iTerm2 通知并响铃。
    ITerm2WithBell,
    /// Kitty 通知。
    Kitty,
    /// Ghostty 通知。
    Ghostty,
    /// 终端响铃。
    TerminalBell,
    /// 通知禁用。
    Disabled,
    /// 配置不支持。
    None,
    /// 自动模式没有可用方法。
    NoMethodAvailable,
    /// 执行通知动作失败。
    Error,
}

impl NotificationMethod {
    /// 返回旧版 analytics 中记录的 method_used 标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::ITerm2 => "iterm2",
            Self::ITerm2WithBell => "iterm2_with_bell",
            Self::Kitty => "kitty",
            Self::Ghostty => "ghostty",
            Self::TerminalBell => "terminal_bell",
            Self::Disabled => "disabled",
            Self::None => "none",
            Self::NoMethodAvailable => "no_method_available",
            Self::Error => "error",
        }
    }
}

/// 通知发送计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationSendPlan {
    /// 旧版 method_used 标签。
    pub method: NotificationMethod,
    /// 需要写入终端的目标序列。
    pub targets: Vec<TerminalNotificationTarget>,
}

/// 终端多路复用器环境。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalMultiplexer {
    /// 未检测到多路复用器。
    #[default]
    None,
    /// tmux DCS passthrough。
    Tmux,
    /// GNU screen DCS passthrough。
    Screen,
}

/// 构建旧版 notifier 的发送计划。
///
/// `channel` 来自全局配置 `preferredNotifChannel`；`terminal` 来自旧版 `env.terminal`；
/// `apple_terminal_bell_disabled` 是调用方通过 macOS Terminal plist 探测出的结果。本函数不执行
/// hooks、不写终端、不调用系统桌面通知，只迁移确定性的通道选择语义。
pub fn build_notification_send_plan(
    channel: NotificationChannel,
    terminal: NotificationTerminal,
    apple_terminal_bell_disabled: bool,
    terminal_write_failed: bool,
) -> NotificationSendPlan {
    if terminal_write_failed {
        return NotificationSendPlan {
            method: NotificationMethod::Error,
            targets: Vec::new(),
        };
    }
    match channel {
        NotificationChannel::Auto => {
            build_auto_notification_send_plan(terminal, apple_terminal_bell_disabled)
        }
        NotificationChannel::ITerm2 => NotificationSendPlan {
            method: NotificationMethod::ITerm2,
            targets: vec![TerminalNotificationTarget::ITerm2],
        },
        NotificationChannel::ITerm2WithBell => NotificationSendPlan {
            method: NotificationMethod::ITerm2WithBell,
            targets: vec![
                TerminalNotificationTarget::ITerm2,
                TerminalNotificationTarget::Bell,
            ],
        },
        NotificationChannel::Kitty => NotificationSendPlan {
            method: NotificationMethod::Kitty,
            targets: vec![TerminalNotificationTarget::Kitty],
        },
        NotificationChannel::Ghostty => NotificationSendPlan {
            method: NotificationMethod::Ghostty,
            targets: vec![TerminalNotificationTarget::Ghostty],
        },
        NotificationChannel::TerminalBell => NotificationSendPlan {
            method: NotificationMethod::TerminalBell,
            targets: vec![TerminalNotificationTarget::Bell],
        },
        NotificationChannel::NotificationsDisabled => NotificationSendPlan {
            method: NotificationMethod::Disabled,
            targets: Vec::new(),
        },
        NotificationChannel::Unknown => NotificationSendPlan {
            method: NotificationMethod::None,
            targets: Vec::new(),
        },
    }
}

fn build_auto_notification_send_plan(
    terminal: NotificationTerminal,
    apple_terminal_bell_disabled: bool,
) -> NotificationSendPlan {
    match terminal {
        NotificationTerminal::AppleTerminal if apple_terminal_bell_disabled => {
            NotificationSendPlan {
                method: NotificationMethod::TerminalBell,
                targets: vec![TerminalNotificationTarget::Bell],
            }
        }
        NotificationTerminal::AppleTerminal => NotificationSendPlan {
            method: NotificationMethod::NoMethodAvailable,
            targets: Vec::new(),
        },
        NotificationTerminal::ITermApp => NotificationSendPlan {
            method: NotificationMethod::ITerm2,
            targets: vec![TerminalNotificationTarget::ITerm2],
        },
        NotificationTerminal::Kitty => NotificationSendPlan {
            method: NotificationMethod::Kitty,
            targets: vec![TerminalNotificationTarget::Kitty],
        },
        NotificationTerminal::Ghostty => NotificationSendPlan {
            method: NotificationMethod::Ghostty,
            targets: vec![TerminalNotificationTarget::Ghostty],
        },
        NotificationTerminal::Other => NotificationSendPlan {
            method: NotificationMethod::NoMethodAvailable,
            targets: Vec::new(),
        },
    }
}

/// 终端进度状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalProgressState {
    /// 清除进度。
    Clear,
    /// 设置确定性进度。
    Running,
    /// 不确定进度。
    Indeterminate,
    /// 错误进度。
    Error,
    /// 完成并清除。
    Completed,
}

/// 终端通知请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotificationRequest {
    /// 通知标题。
    pub title: String,
    /// 通知正文。
    pub message: String,
    /// Kitty 通知 ID。
    pub kitty_id: Option<u32>,
}

impl TerminalNotificationRequest {
    /// 创建终端通知请求。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            title: TERMINAL_NOTIFICATION_DEFAULT_TITLE.to_string(),
            message: message.into(),
            kitty_id: None,
        }
    }

    /// 设置标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// 设置 Kitty 通知 ID。
    pub fn with_kitty_id(mut self, id: u32) -> Self {
        self.kitty_id = Some(id);
        self
    }
}

/// 构造旧版终端通知协议字节序列。
///
/// 该函数只负责协议构造，不直接写终端，便于 CLI、测试和真实桌面后端分别复用。
pub fn build_terminal_notification_sequence(
    target: TerminalNotificationTarget,
    request: &TerminalNotificationRequest,
    multiplexer: TerminalMultiplexer,
) -> Vec<String> {
    match target {
        TerminalNotificationTarget::ITerm2 => {
            let display = format!("{}:\n{}", request.title, request.message);
            vec![wrap_for_multiplexer(
                &osc(false, &["9", &format!("\n\n{display}")]),
                multiplexer,
            )]
        }
        TerminalNotificationTarget::Kitty => {
            let id = request.kitty_id.unwrap_or(0);
            vec![
                wrap_for_multiplexer(
                    &osc(
                        true,
                        &["99", &format!("i={id}:d=0:p=title"), &request.title],
                    ),
                    multiplexer,
                ),
                wrap_for_multiplexer(
                    &osc(true, &["99", &format!("i={id}:p=body"), &request.message]),
                    multiplexer,
                ),
                wrap_for_multiplexer(
                    &osc(true, &["99", &format!("i={id}:d=1:a=focus"), ""]),
                    multiplexer,
                ),
            ]
        }
        TerminalNotificationTarget::Ghostty => vec![wrap_for_multiplexer(
            &osc(false, &["777", "notify", &request.title, &request.message]),
            multiplexer,
        )],
        TerminalNotificationTarget::Bell => vec![TERMINAL_BEL.to_string()],
    }
}

/// 构造旧版 OSC 9;4 进度协议字节序列。
pub fn build_terminal_progress_sequence(
    state: TerminalProgressState,
    percentage: Option<u8>,
    multiplexer: TerminalMultiplexer,
) -> String {
    let sequence = match state {
        TerminalProgressState::Clear | TerminalProgressState::Completed => {
            osc(false, &["9", "4", "0", ""])
        }
        TerminalProgressState::Running => {
            let pct = percentage.unwrap_or(0).min(100).to_string();
            osc(false, &["9", "4", "1", &pct])
        }
        TerminalProgressState::Error => {
            let pct = percentage.unwrap_or(0).min(100).to_string();
            osc(false, &["9", "4", "2", &pct])
        }
        TerminalProgressState::Indeterminate => osc(false, &["9", "4", "3", ""]),
    };
    wrap_for_multiplexer(&sequence, multiplexer)
}

fn osc(use_st_terminator: bool, parts: &[&str]) -> String {
    let terminator = if use_st_terminator {
        ST.to_string()
    } else {
        TERMINAL_BEL.to_string()
    };
    format!("{OSC_PREFIX}{}{terminator}", parts.join(SEP))
}

fn wrap_for_multiplexer(sequence: &str, multiplexer: TerminalMultiplexer) -> String {
    match multiplexer {
        TerminalMultiplexer::None => sequence.to_string(),
        TerminalMultiplexer::Tmux => {
            let escaped = sequence.replace(ESC, "\x1b\x1b");
            format!("\x1bPtmux;{escaped}{ST}")
        }
        TerminalMultiplexer::Screen => format!("\x1bP{sequence}{ST}"),
    }
}

/// 旧版 React 通知队列默认超时。
pub const APP_NOTIFICATION_DEFAULT_TIMEOUT_MS: u64 = 8_000;

/// 旧版通知优先级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppNotificationPriority {
    /// 低优先级。
    Low,
    /// 中优先级。
    Medium,
    /// 高优先级。
    High,
    /// 立即显示。
    Immediate,
}

impl AppNotificationPriority {
    /// 返回旧版 `PRIORITIES` 中的排序值，越小越优先。
    pub fn rank(self) -> u8 {
        match self {
            Self::Immediate => 0,
            Self::High => 1,
            Self::Medium => 2,
            Self::Low => 3,
        }
    }
}

/// 旧版 React 通知内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppNotification {
    /// 通知 key。
    pub key: String,
    /// 文本内容。
    pub text: String,
    /// 优先级。
    pub priority: AppNotificationPriority,
    /// 可选超时。
    pub timeout_ms: Option<u64>,
    /// 会被该通知清理的 key。
    pub invalidates: Vec<String>,
    /// 是否允许按相同 key fold。
    pub foldable: bool,
    /// 当前显示周期的超时 token。
    ///
    /// 旧版 React 实现会在 current 通知被 fold 时清除旧 timeout 并重新创建 timeout。
    /// Rust 状态机用 token 表达同一语义：旧 timeout 事件即使 key 相同，也不能清掉新通知。
    pub timeout_token: u64,
}

impl AppNotification {
    /// 创建旧版 React 通知。
    pub fn new(
        key: impl Into<String>,
        text: impl Into<String>,
        priority: AppNotificationPriority,
    ) -> Self {
        Self {
            key: key.into(),
            text: text.into(),
            priority,
            timeout_ms: None,
            invalidates: Vec::new(),
            foldable: false,
            timeout_token: 0,
        }
    }

    /// 设置超时。
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    /// 设置 invalidates。
    pub fn with_invalidates(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.invalidates = keys.into_iter().map(Into::into).collect();
        self
    }

    /// 标记为可 fold。
    pub fn foldable(mut self) -> Self {
        self.foldable = true;
        self
    }

    /// 返回有效超时。
    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms
            .unwrap_or(APP_NOTIFICATION_DEFAULT_TIMEOUT_MS)
    }

    /// 合并同 key 通知。
    ///
    /// 旧版 fold 回调由调用方提供；Rust 合同模型使用确定性文本拼接表达“保留 fold 后通知”
    /// 的状态转移，避免在核心状态机中引入动态闭包。
    pub fn folded_with(&self, incoming: &AppNotification) -> AppNotification {
        let mut folded = incoming.clone();
        folded.text = if self.text == incoming.text {
            self.text.clone()
        } else {
            format!("{} | {}", self.text, incoming.text)
        };
        if folded.timeout_ms.is_none() {
            folded.timeout_ms = self.timeout_ms;
        }
        folded.foldable = self.foldable || incoming.foldable;
        folded
    }
}

/// 旧版 React 通知队列状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppNotificationQueueState {
    /// 当前显示的通知。
    pub current: Option<AppNotification>,
    /// 等待队列。
    pub queue: Vec<AppNotification>,
    next_timeout_token: u64,
}

impl AppNotificationQueueState {
    /// 创建空队列。
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加通知并执行旧版 `addNotification` 的同步状态转移。
    pub fn add(&mut self, notification: AppNotification) {
        if notification.priority == AppNotificationPriority::Immediate {
            self.add_immediate(notification);
            return;
        }

        if notification.foldable && self.fold_existing(&notification) {
            return;
        }

        if self.contains_key(&notification.key) {
            return;
        }

        let invalidates_current = self.current.as_ref().is_some_and(|current| {
            notification
                .invalidates
                .iter()
                .any(|key| key == &current.key)
        });
        if invalidates_current {
            self.current = None;
        }
        self.queue.retain(|queued| {
            queued.priority != AppNotificationPriority::Immediate
                && !notification
                    .invalidates
                    .iter()
                    .any(|key| key == &queued.key)
        });
        self.queue.push(notification);
        self.process_queue();
    }

    /// 移除通知。
    pub fn remove(&mut self, key: &str) {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.key == key)
        {
            self.current = None;
        }
        self.queue.retain(|notification| notification.key != key);
        self.process_queue();
    }

    /// 当前通知超时。
    pub fn timeout_current(&mut self, key: &str) {
        let Some(token) = self.current_timeout_token() else {
            return;
        };
        self.timeout_current_with_token(key, token);
    }

    /// 返回当前通知的超时 token。
    pub fn current_timeout_token(&self) -> Option<u64> {
        self.current.as_ref().map(|current| current.timeout_token)
    }

    /// 按超时 token 清理当前通知。
    ///
    /// 对照 TS `useNotifications`：fold 当前通知时会 `clearTimeout` 并为 folded 通知创建新的
    /// timeout。调用方应在设置计时器时捕获该 token；旧 token 到期时必须被忽略。
    pub fn timeout_current_with_token(&mut self, key: &str, token: u64) {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.key == key && current.timeout_token == token)
        {
            self.current = None;
            self.process_queue();
        }
    }

    /// 从队列选择下一条通知。
    pub fn process_queue(&mut self) {
        if self.current.is_some() || self.queue.is_empty() {
            return;
        }
        if let Some(index) = next_app_notification_index(&self.queue) {
            let mut next = self.queue.remove(index);
            self.assign_timeout_token(&mut next);
            self.current = Some(next);
        }
    }

    /// 判断 key 是否存在于当前通知或队列。
    pub fn contains_key(&self, key: &str) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| current.key == key)
            || self
                .queue
                .iter()
                .any(|notification| notification.key == key)
    }

    /// 添加 immediate 通知。
    fn add_immediate(&mut self, notification: AppNotification) {
        let mut queue = Vec::new();
        if let Some(current) = self.current.take()
            && current.priority != AppNotificationPriority::Immediate
            && !notification
                .invalidates
                .iter()
                .any(|key| key == &current.key)
        {
            queue.push(current);
        }
        queue.extend(self.queue.drain(..).filter(|queued| {
            queued.priority != AppNotificationPriority::Immediate
                && !notification
                    .invalidates
                    .iter()
                    .any(|key| key == &queued.key)
        }));
        let mut notification = notification;
        self.assign_timeout_token(&mut notification);
        self.current = Some(notification);
        self.queue = queue;
    }

    /// 尝试 fold 到当前通知或队列。
    fn fold_existing(&mut self, notification: &AppNotification) -> bool {
        if let Some(current) = self
            .current
            .as_mut()
            .filter(|current| current.key == notification.key)
        {
            let mut folded = current.folded_with(notification);
            folded.timeout_token = next_timeout_token(&mut self.next_timeout_token);
            *current = folded;
            return true;
        }
        if let Some(queued) = self
            .queue
            .iter_mut()
            .find(|queued| queued.key == notification.key)
        {
            *queued = queued.folded_with(notification);
            return true;
        }
        false
    }

    fn assign_timeout_token(&mut self, notification: &mut AppNotification) {
        notification.timeout_token = next_timeout_token(&mut self.next_timeout_token);
    }
}

fn next_timeout_token(next_timeout_token: &mut u64) -> u64 {
    *next_timeout_token = next_timeout_token.saturating_add(1);
    *next_timeout_token
}

/// 返回旧版 `getNext` 选择的队列索引。
pub fn next_app_notification_index(queue: &[AppNotification]) -> Option<usize> {
    queue
        .iter()
        .enumerate()
        .min_by_key(|(_, notification)| notification.priority.rank())
        .map(|(index, _)| index)
}

/// 通知级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NotificationLevel {
    /// 信息。
    Info,
    /// 成功。
    Success,
    /// 警告。
    Warning,
    /// 错误。
    Error,
}

impl NotificationLevel {
    pub fn icon(self) -> &'static str {
        match self {
            NotificationLevel::Info => "ℹ",
            NotificationLevel::Success => "✓",
            NotificationLevel::Warning => "⚠",
            NotificationLevel::Error => "✗",
        }
    }

    pub fn style(self) -> TextStyle {
        match self {
            NotificationLevel::Info => TextStyle::color(TuiColor::Suggestion),
            NotificationLevel::Success => TextStyle::color(TuiColor::Success),
            NotificationLevel::Warning => TextStyle::color(TuiColor::Warning),
            NotificationLevel::Error => TextStyle::color(TuiColor::Error),
        }
    }
}

/// 单条通知。
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// 通知 ID。
    pub id: u64,
    /// 标题。
    pub title: String,
    /// 详情（可选）。
    pub body: Option<String>,
    /// 级别。
    pub level: NotificationLevel,
    /// 已显示的 tick 数。
    pub ticks: u64,
    /// 自动消失的 tick 数（0 = 不自动消失）。
    pub auto_dismiss_ticks: u64,
    /// 是否已读。
    pub read: bool,
    /// 关联动作标签（可选）。
    pub action_label: Option<String>,
}

impl Notification {
    /// 创建通知。
    pub fn new(id: u64, title: impl Into<String>, level: NotificationLevel) -> Self {
        Self {
            id,
            title: title.into(),
            body: None,
            level,
            ticks: 0,
            auto_dismiss_ticks: 300, // 默认 ~5秒 (假设 60fps)
            read: false,
            action_label: None,
        }
    }

    /// 设置详情。
    pub fn with_body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// 设置自动消失 tick 数。
    pub fn with_auto_dismiss(mut self, ticks: u64) -> Self {
        self.auto_dismiss_ticks = ticks;
        self
    }

    /// 永不自动消失。
    pub fn persistent(mut self) -> Self {
        self.auto_dismiss_ticks = 0;
        self
    }

    /// 设置动作标签。
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }

    /// 是否该消失了。
    pub fn should_dismiss(&self) -> bool {
        self.auto_dismiss_ticks > 0 && self.ticks >= self.auto_dismiss_ticks
    }

    /// 剩余显示时间比例 (0.0 - 1.0)。
    pub fn remaining_ratio(&self) -> f64 {
        if self.auto_dismiss_ticks == 0 {
            return 1.0;
        }
        1.0 - (self.ticks as f64 / self.auto_dismiss_ticks as f64).min(1.0)
    }

    /// 渲染单条通知。
    pub fn render(&self) -> UiNode {
        let mut parts = vec![
            UiNode::styled_text(format!("{} ", self.level.icon()), self.level.style()),
            UiNode::styled_text(&self.title, self.level.style()),
        ];

        if let Some(body) = &self.body {
            parts.push(UiNode::styled_text(
                format!(" - {}", body),
                TextStyle::dim(),
            ));
        }

        if let Some(action) = &self.action_label {
            parts.push(UiNode::styled_text(
                format!(" [{}]", action),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 进度条（自动消失时）
        if self.auto_dismiss_ticks > 0 {
            let ratio = self.remaining_ratio();
            let bar_width = 8;
            let filled = (ratio * bar_width as f64).round() as usize;
            let bar: String = "█".repeat(filled) + &"░".repeat(bar_width - filled);
            parts.push(UiNode::styled_text(format!(" {}", bar), TextStyle::dim()));
        }

        UiNode::row(parts)
    }
}

/// 通知管理器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationManager {
    /// 通知列表。
    pub notifications: Vec<Notification>,
    /// 下一个 ID。
    next_id: u64,
    /// 最大通知数。
    pub max_notifications: usize,
    /// 是否显示通知面板。
    pub show_panel: bool,
    /// 面板中选中的索引。
    pub selected: usize,
}

impl NotificationManager {
    /// 创建通知管理器。
    pub fn new() -> Self {
        Self {
            notifications: Vec::new(),
            next_id: 1,
            max_notifications: 50,
            show_panel: false,
            selected: 0,
        }
    }

    /// 添加通知。
    pub fn push(&mut self, mut notification: Notification) -> u64 {
        notification.id = self.next_id;
        self.next_id += 1;
        let id = notification.id;
        self.notifications.push(notification);
        if self.notifications.len() > self.max_notifications {
            self.notifications.remove(0);
        }
        id
    }

    /// 添加信息通知。
    pub fn info(&mut self, title: impl Into<String>) -> u64 {
        self.push(Notification::new(0, title, NotificationLevel::Info))
    }

    /// 添加成功通知。
    pub fn success(&mut self, title: impl Into<String>) -> u64 {
        self.push(Notification::new(0, title, NotificationLevel::Success))
    }

    /// 添加警告通知。
    pub fn warning(&mut self, title: impl Into<String>) -> u64 {
        self.push(Notification::new(0, title, NotificationLevel::Warning))
    }

    /// 添加错误通知。
    pub fn error(&mut self, title: impl Into<String>) -> u64 {
        self.push(Notification::new(0, title, NotificationLevel::Error))
    }

    /// 关闭通知。
    pub fn dismiss(&mut self, id: u64) {
        self.notifications.retain(|n| n.id != id);
    }

    /// 标记为已读。
    pub fn mark_read(&mut self, id: u64) {
        if let Some(n) = self.notifications.iter_mut().find(|n| n.id == id) {
            n.read = true;
        }
    }

    /// 全部标记为已读。
    pub fn mark_all_read(&mut self) {
        for n in &mut self.notifications {
            n.read = true;
        }
    }

    /// 清除所有通知。
    pub fn clear(&mut self) {
        self.notifications.clear();
    }

    /// 未读数量。
    pub fn unread_count(&self) -> usize {
        self.notifications.iter().filter(|n| !n.read).count()
    }

    /// Tick 推进，移除过期通知。
    pub fn tick(&mut self) {
        for n in &mut self.notifications {
            n.ticks += 1;
        }
        self.notifications.retain(|n| !n.should_dismiss());
    }

    /// 切换面板显示。
    pub fn toggle_panel(&mut self) {
        self.show_panel = !self.show_panel;
        if self.show_panel {
            self.selected = 0;
        }
    }

    /// 向上选择。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下选择。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.notifications.len() {
            self.selected += 1;
        }
    }

    /// 渲染 Toast 通知（最新的几条）。
    pub fn render_toast(&self, max_visible: usize) -> UiNode {
        let visible: Vec<&Notification> =
            self.notifications.iter().rev().take(max_visible).collect();

        if visible.is_empty() {
            return UiNode::EmptyLine;
        }

        let rows: Vec<UiNode> = visible.iter().map(|n| n.render()).collect();
        UiNode::column(rows)
    }

    pub fn render_panel(&self) -> UiNode {
        self.render_panel_for_locale(get_language())
    }

    /// 按指定语言渲染通知面板。
    pub fn render_panel_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.notifications.title"),
                TextStyle::bold(),
            ),
            UiNode::text("  "),
            UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.notifications.unread",
                    &[("count", &self.unread_count().to_string())],
                ),
                TextStyle::dim(),
            ),
        ])];
        rows.push(UiNode::EmptyLine);

        if self.notifications.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.notifications.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, n) in self.notifications.iter().enumerate().rev() {
                let selected = i == self.selected;
                let prefix = if selected { "> " } else { "  " };
                let read_marker = if n.read { " " } else { "●" };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else if !n.read {
                    n.level.style()
                } else {
                    TextStyle::dim()
                };
                rows.push(UiNode::styled_text(
                    format!("{}{}{} {}", prefix, read_marker, n.level.icon(), n.title),
                    style,
                ));
                if selected && let Some(body) = &n.body {
                    rows.push(UiNode::styled_text(
                        format!("    {}", body),
                        TextStyle::dim(),
                    ));
                }
            }
        }
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.notifications.controls"),
            TextStyle::dim(),
        ));
        UiNode::column(rows)
    }
}

impl Default for NotificationManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_level_icons() {
        assert_eq!(NotificationLevel::Info.icon(), "ℹ");
        assert_eq!(NotificationLevel::Success.icon(), "✓");
        assert_eq!(NotificationLevel::Warning.icon(), "⚠");
        assert_eq!(NotificationLevel::Error.icon(), "✗");
    }

    #[test]
    fn terminal_notification_sequences_match_legacy_protocols() {
        let request = TerminalNotificationRequest::new("任务完成")
            .with_title("Poem Code")
            .with_kitty_id(42);

        let iterm = build_terminal_notification_sequence(
            TerminalNotificationTarget::ITerm2,
            &request,
            TerminalMultiplexer::None,
        );
        assert_eq!(iterm, vec!["\x1b]9;\n\nPoem Code:\n任务完成\x07"]);

        let kitty = build_terminal_notification_sequence(
            TerminalNotificationTarget::Kitty,
            &request,
            TerminalMultiplexer::None,
        );
        assert_eq!(
            kitty,
            vec![
                "\x1b]99;i=42:d=0:p=title;Poem Code\x1b\\",
                "\x1b]99;i=42:p=body;任务完成\x1b\\",
                "\x1b]99;i=42:d=1:a=focus;\x1b\\",
            ]
        );

        let ghostty = build_terminal_notification_sequence(
            TerminalNotificationTarget::Ghostty,
            &request,
            TerminalMultiplexer::None,
        );
        assert_eq!(ghostty, vec!["\x1b]777;notify;Poem Code;任务完成\x07"]);

        let bell = build_terminal_notification_sequence(
            TerminalNotificationTarget::Bell,
            &request,
            TerminalMultiplexer::Tmux,
        );
        assert_eq!(bell, vec!["\x07"]);
    }

    #[test]
    fn terminal_notification_wraps_multiplexer_passthrough() {
        let request = TerminalNotificationRequest::new("done");
        let tmux = build_terminal_notification_sequence(
            TerminalNotificationTarget::Ghostty,
            &request,
            TerminalMultiplexer::Tmux,
        );
        assert_eq!(
            tmux,
            vec!["\x1bPtmux;\x1b\x1b]777;notify;Poem Code;done\x07\x1b\\"]
        );

        let screen = build_terminal_notification_sequence(
            TerminalNotificationTarget::Ghostty,
            &request,
            TerminalMultiplexer::Screen,
        );
        assert_eq!(
            screen,
            vec!["\x1bP\x1b]777;notify;Poem Code;done\x07\x1b\\"]
        );
    }

    #[test]
    fn terminal_progress_sequences_match_legacy_osc_9_4() {
        assert_eq!(
            build_terminal_progress_sequence(
                TerminalProgressState::Running,
                Some(150),
                TerminalMultiplexer::None
            ),
            "\x1b]9;4;1;100\x07"
        );
        assert_eq!(
            build_terminal_progress_sequence(
                TerminalProgressState::Error,
                Some(12),
                TerminalMultiplexer::None
            ),
            "\x1b]9;4;2;12\x07"
        );
        assert_eq!(
            build_terminal_progress_sequence(
                TerminalProgressState::Indeterminate,
                None,
                TerminalMultiplexer::None
            ),
            "\x1b]9;4;3;\x07"
        );
        assert_eq!(
            build_terminal_progress_sequence(
                TerminalProgressState::Completed,
                Some(100),
                TerminalMultiplexer::None
            ),
            "\x1b]9;4;0;\x07"
        );
    }

    #[test]
    fn notification_send_plan_matches_legacy_channels() {
        let iterm = build_notification_send_plan(
            NotificationChannel::parse("iterm2"),
            NotificationTerminal::Other,
            false,
            false,
        );
        assert_eq!(iterm.method.label(), "iterm2");
        assert_eq!(iterm.targets, vec![TerminalNotificationTarget::ITerm2]);

        let iterm_bell = build_notification_send_plan(
            NotificationChannel::parse("iterm2_with_bell"),
            NotificationTerminal::Other,
            false,
            false,
        );
        assert_eq!(iterm_bell.method.label(), "iterm2_with_bell");
        assert_eq!(
            iterm_bell.targets,
            vec![
                TerminalNotificationTarget::ITerm2,
                TerminalNotificationTarget::Bell
            ]
        );

        let disabled = build_notification_send_plan(
            NotificationChannel::parse("notifications_disabled"),
            NotificationTerminal::Kitty,
            false,
            false,
        );
        assert_eq!(disabled.method.label(), "disabled");
        assert!(disabled.targets.is_empty());

        let unknown = build_notification_send_plan(
            NotificationChannel::parse("bad"),
            NotificationTerminal::Kitty,
            false,
            false,
        );
        assert_eq!(unknown.method.label(), "none");
        assert!(unknown.targets.is_empty());

        let error = build_notification_send_plan(
            NotificationChannel::parse("kitty"),
            NotificationTerminal::Kitty,
            false,
            true,
        );
        assert_eq!(error.method.label(), "error");
        assert!(error.targets.is_empty());
    }

    #[test]
    fn notification_auto_plan_matches_legacy_terminal_detection() {
        let apple_without_bell = build_notification_send_plan(
            NotificationChannel::Auto,
            NotificationTerminal::parse("Apple_Terminal"),
            true,
            false,
        );
        assert_eq!(apple_without_bell.method.label(), "terminal_bell");
        assert_eq!(
            apple_without_bell.targets,
            vec![TerminalNotificationTarget::Bell]
        );

        let apple_normal = build_notification_send_plan(
            NotificationChannel::Auto,
            NotificationTerminal::AppleTerminal,
            false,
            false,
        );
        assert_eq!(apple_normal.method.label(), "no_method_available");
        assert!(apple_normal.targets.is_empty());

        for (terminal, method, target) in [
            (
                NotificationTerminal::parse("iTerm.app"),
                NotificationMethod::ITerm2,
                TerminalNotificationTarget::ITerm2,
            ),
            (
                NotificationTerminal::parse("kitty"),
                NotificationMethod::Kitty,
                TerminalNotificationTarget::Kitty,
            ),
            (
                NotificationTerminal::parse("ghostty"),
                NotificationMethod::Ghostty,
                TerminalNotificationTarget::Ghostty,
            ),
        ] {
            let plan =
                build_notification_send_plan(NotificationChannel::Auto, terminal, false, false);
            assert_eq!(plan.method, method);
            assert_eq!(plan.targets, vec![target]);
        }

        let other = build_notification_send_plan(
            NotificationChannel::Auto,
            NotificationTerminal::parse("xterm-256color"),
            false,
            false,
        );
        assert_eq!(other.method.label(), "no_method_available");
        assert!(other.targets.is_empty());
    }

    #[test]
    fn app_notification_queue_selects_legacy_priority_order() {
        let queue = vec![
            AppNotification::new("low", "low", AppNotificationPriority::Low),
            AppNotification::new("high", "high", AppNotificationPriority::High),
            AppNotification::new("medium", "medium", AppNotificationPriority::Medium),
        ];
        assert_eq!(next_app_notification_index(&queue), Some(1));
    }

    #[test]
    fn app_notification_queue_handles_immediate_invalidation_and_timeout() {
        let mut state = AppNotificationQueueState::new();
        state.add(AppNotification::new(
            "normal",
            "normal",
            AppNotificationPriority::Medium,
        ));
        assert_eq!(state.current.as_ref().unwrap().key, "normal");

        state.add(AppNotification::new(
            "queued",
            "queued",
            AppNotificationPriority::High,
        ));
        assert_eq!(state.queue.len(), 1);

        state.add(
            AppNotification::new("urgent", "urgent", AppNotificationPriority::Immediate)
                .with_invalidates(["queued"]),
        );
        assert_eq!(state.current.as_ref().unwrap().key, "urgent");
        assert_eq!(state.queue.len(), 1);
        assert_eq!(state.queue[0].key, "normal");

        state.timeout_current("urgent");
        assert_eq!(state.current.as_ref().unwrap().key, "normal");
        assert!(state.queue.is_empty());
    }

    #[test]
    fn app_notification_queue_deduplicates_and_folds_by_key() {
        let mut state = AppNotificationQueueState::new();
        state.add(AppNotification::new(
            "build",
            "started",
            AppNotificationPriority::Medium,
        ));
        state.add(AppNotification::new(
            "build",
            "duplicate",
            AppNotificationPriority::High,
        ));
        assert_eq!(state.current.as_ref().unwrap().text, "started");
        assert!(state.queue.is_empty());

        state.add(
            AppNotification::new("build", "finished", AppNotificationPriority::High).foldable(),
        );
        assert_eq!(state.current.as_ref().unwrap().text, "started | finished");

        state.add(AppNotification::new(
            "deploy",
            "queued",
            AppNotificationPriority::Low,
        ));
        state.add(AppNotification::new("deploy", "ready", AppNotificationPriority::Low).foldable());
        assert_eq!(state.queue[0].text, "queued | ready");
    }

    #[test]
    fn app_notification_folded_current_resets_timeout_token() {
        let mut state = AppNotificationQueueState::new();
        state.add(AppNotification::new(
            "build",
            "started",
            AppNotificationPriority::Medium,
        ));
        let stale_token = state.current_timeout_token().unwrap();

        state.add(
            AppNotification::new("build", "finished", AppNotificationPriority::Medium).foldable(),
        );
        let folded_token = state.current_timeout_token().unwrap();

        assert_ne!(stale_token, folded_token);
        assert_eq!(state.current.as_ref().unwrap().text, "started | finished");

        state.timeout_current_with_token("build", stale_token);
        assert_eq!(state.current.as_ref().unwrap().text, "started | finished");

        state.timeout_current_with_token("build", folded_token);
        assert!(state.current.is_none());
    }

    #[test]
    fn app_notification_queue_remove_processes_next() {
        let mut state = AppNotificationQueueState::new();
        state.add(AppNotification::new("a", "a", AppNotificationPriority::Low));
        state.add(AppNotification::new(
            "b",
            "b",
            AppNotificationPriority::High,
        ));
        state.remove("a");
        assert_eq!(state.current.as_ref().unwrap().key, "b");
        assert!(state.queue.is_empty());
    }

    #[test]
    fn notification_auto_dismiss() {
        let mut n = Notification::new(1, "test", NotificationLevel::Info).with_auto_dismiss(10);
        assert!(!n.should_dismiss());
        n.ticks = 10;
        assert!(n.should_dismiss());
    }

    #[test]
    fn notification_persistent() {
        let mut n = Notification::new(1, "test", NotificationLevel::Info).persistent();
        n.ticks = 1000;
        assert!(!n.should_dismiss());
    }

    #[test]
    fn notification_remaining_ratio() {
        let mut n = Notification::new(1, "test", NotificationLevel::Info).with_auto_dismiss(100);
        assert_eq!(n.remaining_ratio(), 1.0);
        n.ticks = 50;
        assert!((n.remaining_ratio() - 0.5).abs() < 0.01);
        n.ticks = 100;
        assert_eq!(n.remaining_ratio(), 0.0);
    }

    #[test]
    fn notification_render() {
        let n = Notification::new(1, "Build complete", NotificationLevel::Success)
            .with_body("All tests passed");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&n.render());
        assert!(output.contains("Build complete"));
        assert!(output.contains("All tests passed"));
    }

    #[test]
    fn notification_render_with_action() {
        let n = Notification::new(1, "Update available", NotificationLevel::Info)
            .with_action("Upgrade");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&n.render());
        assert!(output.contains("Upgrade"));
    }

    #[test]
    fn notification_manager_push() {
        let mut mgr = NotificationManager::new();
        let id = mgr.info("test");
        assert_eq!(id, 1);
        assert_eq!(mgr.notifications.len(), 1);
        let id2 = mgr.success("done");
        assert_eq!(id2, 2);
    }

    #[test]
    fn notification_manager_dismiss() {
        let mut mgr = NotificationManager::new();
        let id = mgr.info("test");
        assert_eq!(mgr.notifications.len(), 1);
        mgr.dismiss(id);
        assert!(mgr.notifications.is_empty());
    }

    #[test]
    fn notification_manager_unread() {
        let mut mgr = NotificationManager::new();
        mgr.info("a");
        mgr.info("b");
        assert_eq!(mgr.unread_count(), 2);
        mgr.mark_read(1);
        assert_eq!(mgr.unread_count(), 1);
        mgr.mark_all_read();
        assert_eq!(mgr.unread_count(), 0);
    }

    #[test]
    fn notification_manager_tick() {
        let mut mgr = NotificationManager::new();
        mgr.push(Notification::new(0, "test", NotificationLevel::Info).with_auto_dismiss(3));
        assert_eq!(mgr.notifications.len(), 1);
        mgr.tick();
        mgr.tick();
        mgr.tick();
        assert!(mgr.notifications.is_empty());
    }

    #[test]
    fn notification_manager_max() {
        let mut mgr = NotificationManager::new();
        mgr.max_notifications = 3;
        mgr.info("a");
        mgr.info("b");
        mgr.info("c");
        mgr.info("d");
        assert_eq!(mgr.notifications.len(), 3);
    }

    #[test]
    fn notification_manager_panel() {
        let mut mgr = NotificationManager::new();
        mgr.info("a");
        mgr.info("b");
        assert!(!mgr.show_panel);
        mgr.toggle_panel();
        assert!(mgr.show_panel);
        mgr.move_down();
        assert_eq!(mgr.selected, 1);
        mgr.move_up();
        assert_eq!(mgr.selected, 0);
    }

    #[test]
    fn notification_manager_clear() {
        let mut mgr = NotificationManager::new();
        mgr.info("a");
        mgr.info("b");
        mgr.clear();
        assert!(mgr.notifications.is_empty());
    }

    #[test]
    fn notification_manager_toast() {
        let mut mgr = NotificationManager::new();
        mgr.info("first");
        mgr.info("second");
        mgr.info("third");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&mgr.render_toast(2));
        assert!(output.contains("third"));
        assert!(output.contains("second"));
    }

    #[test]
    fn notification_manager_panel_render() {
        let mut mgr = NotificationManager::new();
        mgr.info("Test notification");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&mgr.render_panel_for_locale(Locale::En));
        assert!(output.contains("Notifications"));
        assert!(output.contains("Test notification"));
        assert!(output.contains("unread"));
    }

    #[test]
    fn notification_level_ordering() {
        assert!(NotificationLevel::Info < NotificationLevel::Error);
        assert!(NotificationLevel::Warning < NotificationLevel::Error);
    }
}
