use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode};
use std::cmp::min;

/// 通知级别。
///
/// 该枚举对应旧状态通知和 PromptInput 通知中的常用语义等级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    /// 普通信息。
    Info,
    /// 成功信息。
    Success,
    /// 警告信息。
    Warning,
    /// 错误信息。
    Error,
}

impl NoticeLevel {
    /// 返回通知级别对应的样式。
    ///
    /// `self` 是通知级别；返回值用于离屏渲染。
    pub fn style(self) -> TextStyle {
        match self {
            NoticeLevel::Info => TextStyle::dim(),
            NoticeLevel::Success => TextStyle::color(TuiColor::Success),
            NoticeLevel::Warning => TextStyle::color(TuiColor::Warning),
            NoticeLevel::Error => TextStyle::color(TuiColor::Error),
        }
    }

    /// 返回通知级别前缀。
    ///
    /// 返回值保持短文本，避免窄终端下挤占主体内容。
    pub fn prefix(self) -> &'static str {
        match self {
            NoticeLevel::Info => "info",
            NoticeLevel::Success => "ok",
            NoticeLevel::Warning => "warn",
            NoticeLevel::Error => "error",
        }
    }
}

/// UI 通知。
///
/// 该结构保存通知栏中的单条消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// 通知级别。
    pub level: NoticeLevel,
    /// 通知文本。
    pub message: String,
}

impl Notice {
    /// 构造 UI 通知。
    ///
    /// `level` 是通知级别；`message` 是通知文本。
    pub fn new(level: NoticeLevel, message: impl Into<String>) -> Self {
        Self {
            level,
            message: message.into(),
        }
    }
}

/// 渲染通知列表。
///
/// `notices` 是通知集合；返回值按旧 StatusNotices 风格逐行展示。
pub fn notices_view(notices: &[Notice]) -> UiNode {
    UiNode::column(
        notices
            .iter()
            .map(|notice| {
                UiNode::styled_text(
                    format!("[{}] {}", notice.level.prefix(), notice.message),
                    notice.level.style(),
                )
            })
            .collect(),
    )
}

/// 状态栏状态。
///
/// 该结构对齐旧 StatusLine/DevBar 中常见的模型、目录、权限和慢操作信息。
#[derive(Debug, Clone)]
pub struct StatusBarState {
    /// 当前模型。
    pub model: String,
    /// 权限模式。
    pub permission: String,
    /// 当前目录。
    pub cwd: String,
    /// 最近慢操作。
    pub slow_operations: Vec<String>,
    /// 努力级别。
    pub effort: Option<EffortLevel>,
    /// 速率限制。
    pub rate_limit: RateLimitState,
    /// 会话名称。
    pub session_name: Option<String>,
    /// Context 使用百分比。
    pub context_percentage: Option<f64>,
}

impl PartialEq for StatusBarState {
    fn eq(&self, other: &Self) -> bool {
        self.model == other.model
            && self.permission == other.permission
            && self.cwd == other.cwd
            && self.slow_operations == other.slow_operations
            && self.effort == other.effort
            && self.session_name == other.session_name
    }
}

impl StatusBarState {
    /// 构造快照用状态栏。
    ///
    /// 返回值不读取真实慢操作缓存。
    pub fn default_for_snapshot() -> Self {
        Self {
            model: "model not selected".to_string(),
            permission: "Ask".to_string(),
            cwd: ".".to_string(),
            slow_operations: vec!["render (42ms)".to_string()],
            effort: Some(EffortLevel::Medium),
            rate_limit: RateLimitState::new(),
            session_name: None,
            context_percentage: Some(35.0),
        }
    }
}

/// 渲染状态栏。
///
/// `state` 是状态栏状态；返回值是一行紧凑状态文本。
pub fn status_bar(state: &StatusBarState) -> UiNode {
    let mut items: Vec<UiNode> = Vec::new();

    // 模型
    items.push(UiNode::styled_text(
        format!(" {} ", state.model),
        TextStyle::color(TuiColor::AnsiCyan),
    ));

    // 努力级别
    if let Some(effort) = state.effort {
        items.push(UiNode::styled_text(
            format!("{} ", effort.symbol()),
            TextStyle::color(TuiColor::Warning),
        ));
    }

    // 权限模式
    items.push(UiNode::styled_text(
        format!("{} ", state.permission),
        TextStyle::dim(),
    ));

    // Context 百分比
    if let Some(pct) = state.context_percentage {
        let style = if pct > 80.0 {
            TextStyle::color(TuiColor::Error)
        } else if pct > 50.0 {
            TextStyle::color(TuiColor::Warning)
        } else {
            TextStyle::dim()
        };
        items.push(UiNode::styled_text(format!("ctx:{:.0}% ", pct), style));
    }

    // 速率限制
    if state.rate_limit.has_info() {
        items.push(state.rate_limit.render());
        items.push(UiNode::text(" "));
    }

    // 会话名
    if let Some(ref name) = state.session_name {
        items.push(UiNode::styled_text(format!("{} ", name), TextStyle::dim()));
    }

    // 分隔
    items.push(UiNode::styled_text("│", TextStyle::dim()));

    // 最近慢操作
    if !state.slow_operations.is_empty() {
        items.push(UiNode::styled_text(
            format!(
                " {} ",
                state
                    .slow_operations
                    .iter()
                    .rev()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join(" · ")
            ),
            TextStyle::dim(),
        ));
    }

    // cwd（截断）
    let cwd_display = if state.cwd.len() > 30 {
        format!("...{}", &state.cwd[state.cwd.len() - 27..])
    } else {
        state.cwd.clone()
    };
    items.push(UiNode::styled_text(
        format!(" {} ", cwd_display),
        TextStyle::dim(),
    ));

    UiNode::row(items)
}

/// Agent 进度状态。
///
/// 该结构重建旧 `AgentProgressLine` 的核心显示字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProgressState {
    /// Agent 类型。
    pub agent_type: String,
    /// 说明文本。
    pub description: Option<String>,
    /// 工具调用次数。
    pub tool_use_count: u64,
    /// token 数。
    pub tokens: Option<u64>,
    /// 是否为最后一个节点。
    pub is_last: bool,
    /// 是否已经完成。
    pub is_resolved: bool,
    /// 是否错误。
    pub is_error: bool,
    /// 最近工具信息。
    pub last_tool_info: Option<String>,
}

impl AgentProgressState {
    /// 构造快照用 Agent 进度。
    ///
    /// 返回值表达一个进行中的 agent。
    pub fn default_for_snapshot() -> Self {
        Self {
            agent_type: "general".to_string(),
            description: Some("planning".to_string()),
            tool_use_count: 2,
            tokens: Some(1280),
            is_last: true,
            is_resolved: false,
            is_error: false,
            last_tool_info: Some("Reading workspace".to_string()),
        }
    }
}

/// 渲染 Agent 进度行。
///
/// `state` 是进度状态；返回值保留树形前缀、统计和状态文本。
pub fn agent_progress_line(state: &AgentProgressState) -> UiNode {
    let tree = if state.is_last { "└─" } else { "├─" };
    let status = if !state.is_resolved {
        state
            .last_tool_info
            .as_deref()
            .unwrap_or("Initializing…")
            .to_string()
    } else if state.is_error {
        "Error".to_string()
    } else {
        "Done".to_string()
    };
    let mut title = state.agent_type.clone();
    if let Some(description) = &state.description {
        title.push_str(" (");
        title.push_str(description);
        title.push(')');
    }
    let mut meta = poem_i18n::t_with_params(
        "tui.text.c58be988319a",
        &[("p0", &format!("{}", state.tool_use_count))],
    );
    if let Some(tokens) = state.tokens {
        meta.push_str(&format!(" · {tokens} tokens"));
    }
    UiNode::column(vec![
        UiNode::row(vec![
            UiNode::styled_text(format!("   {tree} "), TextStyle::dim()),
            UiNode::styled_text(title, TextStyle::bold()),
            UiNode::styled_text(format!(" · {meta}"), TextStyle::dim()),
        ]),
        UiNode::row(vec![
            UiNode::styled_text("      ⎿  ", TextStyle::dim()),
            UiNode::styled_text(status, TextStyle::dim()),
        ]),
    ])
}

/// 命令面板项。
///
/// 该结构对应旧 help/command select 中的一条命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandItem {
    /// 命令名称。
    pub name: String,
    /// 命令说明。
    pub description: String,
}

impl CommandItem {
    /// 构造命令面板项。
    ///
    /// `name` 是命令名；`description` 是说明文本。
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
        }
    }
}

/// 命令面板状态。
///
/// 该结构保存过滤文本和当前选中项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPaletteState {
    /// 全部命令。
    pub commands: Vec<CommandItem>,
    /// 过滤文本。
    pub filter: String,
    /// 当前选中项。
    pub selected_index: usize,
}

impl CommandPaletteState {
    /// 构造命令面板状态。
    ///
    /// `commands` 是全部命令；返回值默认无过滤。
    pub fn new(commands: Vec<CommandItem>) -> Self {
        Self {
            commands,
            filter: String::new(),
            selected_index: 0,
        }
    }

    /// 设置过滤文本。
    ///
    /// `filter` 是新的过滤文本；函数会重置选中项到第一条。
    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.filter = filter.into();
        self.selected_index = 0;
    }

    /// 返回过滤后的命令。
    ///
    /// 返回值按名称和说明做大小写不敏感包含匹配。
    pub fn filtered_commands(&self) -> Vec<&CommandItem> {
        let needle = self.filter.to_ascii_lowercase();
        self.commands
            .iter()
            .filter(|command| {
                needle.is_empty()
                    || command.name.to_ascii_lowercase().contains(&needle)
                    || command.description.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// 应用命令面板按键。
    ///
    /// `event` 是按键事件；返回值在确认时包含命令名。
    pub fn apply_key(&mut self, event: &KeyEvent) -> Option<String> {
        let count = self.filtered_commands().len();
        match event.code {
            KeyCode::Up => {
                self.selected_index = self.selected_index.saturating_sub(1);
                None
            }
            KeyCode::Down => {
                self.selected_index = min(self.selected_index + 1, count.saturating_sub(1));
                None
            }
            KeyCode::Enter => self
                .filtered_commands()
                .get(self.selected_index)
                .map(|command| command.name.clone()),
            _ => None,
        }
    }
}

/// 渲染命令面板。
///
/// `state` 是命令面板状态；`visible_rows` 是最大显示数量。
pub fn command_palette(state: &CommandPaletteState, visible_rows: usize) -> UiNode {
    let commands = state.filtered_commands();
    let rows = commands
        .into_iter()
        .take(visible_rows)
        .enumerate()
        .map(|(index, command)| {
            let pointer = if index == state.selected_index {
                "> "
            } else {
                "  "
            };
            let style = if index == state.selected_index {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            UiNode::styled_text(
                format!("{pointer}/{:<12} {}", command.name, command.description),
                style,
            )
        })
        .collect();
    UiNode::column(rows)
}

/// Diff 行类型。
///
/// 该枚举对应旧 StructuredDiff/FileEditToolDiff 中的新增、删除和上下文行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// 上下文行。
    Context,
    /// 新增行。
    Added,
    /// 删除行。
    Removed,
}

/// Diff 行。
///
/// 该结构保存单行 diff 文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    /// 行类型。
    pub kind: DiffLineKind,
    /// 行文本。
    pub text: String,
}

impl DiffLine {
    /// 构造 diff 行。
    ///
    /// `kind` 是行类型；`text` 是文本内容。
    pub fn new(kind: DiffLineKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
}

/// 渲染 diff 视图。
///
/// `file_path` 是文件路径；`lines` 是 diff 行集合。
/// 返回值使用 `+`、`-` 和空格前缀，并按语义色渲染。
pub fn diff_view(file_path: impl Into<String>, lines: &[DiffLine]) -> UiNode {
    let mut rows = vec![UiNode::styled_text(file_path, TextStyle::bold())];
    rows.extend(lines.iter().map(|line| {
        let (prefix, style) = match line.kind {
            DiffLineKind::Context => (" ", TextStyle::dim()),
            DiffLineKind::Added => ("+", TextStyle::color(TuiColor::Success)),
            DiffLineKind::Removed => ("-", TextStyle::color(TuiColor::Error)),
        };
        UiNode::styled_text(format!("{prefix}{}", line.text), style)
    }));
    UiNode::column(rows)
}

/// 成本跟踪器。
///
/// 跟踪 API 调用的 token 使用量和成本。
#[derive(Debug, Clone, PartialEq)]
pub struct CostTracker {
    /// 输入 token 总数。
    pub input_tokens: u64,
    /// 输出 token 总数。
    pub output_tokens: u64,
    /// 缓存 token 总数。
    pub cache_read_tokens: u64,
    /// 缓存写入 token 总数。
    pub cache_write_tokens: u64,
    /// 总成本（美元）。
    pub total_cost: f64,
    /// 请求数量。
    pub request_count: u64,
    /// 总耗时（毫秒）。
    pub total_duration_ms: u64,
    /// API 耗时（毫秒）。
    pub api_duration_ms: u64,
    /// 添加行数。
    pub lines_added: u64,
    /// 删除行数。
    pub lines_removed: u64,
    /// 模型名称。
    pub model: String,
    /// 输入 token 单价（美元/token）。
    pub input_price_per_token: f64,
    /// 输出 token 单价（美元/token）。
    pub output_price_per_token: f64,
}

impl CostTracker {
    /// 创建成本跟踪器。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_cost: 0.0,
            request_count: 0,
            total_duration_ms: 0,
            api_duration_ms: 0,
            lines_added: 0,
            lines_removed: 0,
            model: model.into(),
            // 默认 Claude Sonnet 定价：$3/MTok 输入，$15/MTok 输出
            input_price_per_token: 0.000_003,
            output_price_per_token: 0.000_015,
        }
    }

    /// 设置自定义定价。
    pub fn with_pricing(mut self, input_per_token: f64, output_per_token: f64) -> Self {
        self.input_price_per_token = input_per_token;
        self.output_price_per_token = output_per_token;
        self
    }

    /// 记录一次请求。
    pub fn record_request(&mut self, input_tokens: u64, output_tokens: u64, duration_ms: u64) {
        self.input_tokens += input_tokens;
        self.output_tokens += output_tokens;
        self.request_count += 1;
        self.total_duration_ms += duration_ms;
        self.api_duration_ms += duration_ms;
        self.total_cost += self.calculate_cost(input_tokens, output_tokens);
    }

    /// 记录缓存使用。
    pub fn record_cache(&mut self, read_tokens: u64, write_tokens: u64) {
        self.cache_read_tokens += read_tokens;
        self.cache_write_tokens += write_tokens;
    }

    /// 记录行数变更。
    pub fn record_lines(&mut self, added: u64, removed: u64) {
        self.lines_added += added;
        self.lines_removed += removed;
    }

    /// 计算成本。
    fn calculate_cost(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        let input_cost = (input_tokens as f64) * self.input_price_per_token;
        let output_cost = (output_tokens as f64) * self.output_price_per_token;
        input_cost + output_cost
    }

    /// 获取总 token 数。
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    /// 格式化 token 数量。
    pub fn format_tokens(tokens: u64) -> String {
        if tokens >= 1_000_000 {
            format!("{:.1}M", tokens as f64 / 1_000_000.0)
        } else if tokens >= 1_000 {
            format!("{:.1}K", tokens as f64 / 1_000.0)
        } else {
            format!("{tokens}")
        }
    }

    /// 格式化成本。
    pub fn format_cost(&self) -> String {
        if self.total_cost >= 1.0 {
            format!("${:.2}", self.total_cost)
        } else if self.total_cost >= 0.01 {
            format!("${:.3}", self.total_cost)
        } else {
            format!("${:.4}", self.total_cost)
        }
    }

    /// 格式化持续时间。
    pub fn format_duration(&self) -> String {
        let secs = self.total_duration_ms / 1000;
        if secs >= 3600 {
            format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
        } else if secs >= 60 {
            format!("{}m{}s", secs / 60, secs % 60)
        } else {
            format!("{secs}s")
        }
    }

    /// 渲染成本摘要。
    pub fn render_summary(&self) -> UiNode {
        let tokens_str = Self::format_tokens(self.total_tokens());
        let cost_str = self.format_cost();
        let duration_str = self.format_duration();

        UiNode::row(vec![
            UiNode::styled_text(format!("{} tokens", tokens_str), TextStyle::default()),
            UiNode::styled_text(" · ", TextStyle::dim()),
            UiNode::styled_text(cost_str, TextStyle::color(TuiColor::Warning)),
            UiNode::styled_text(" · ", TextStyle::dim()),
            UiNode::styled_text(duration_str, TextStyle::dim()),
        ])
    }

    /// 渲染详细统计。
    pub fn render_detail(&self) -> UiNode {
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            format!("Model: {}", self.model),
            TextStyle::bold(),
        ));
        rows.push(UiNode::styled_text(
            format!(
                "Tokens: {} in / {} out",
                Self::format_tokens(self.input_tokens),
                Self::format_tokens(self.output_tokens)
            ),
            TextStyle::default(),
        ));

        if self.cache_read_tokens > 0 || self.cache_write_tokens > 0 {
            rows.push(UiNode::styled_text(
                format!(
                    "Cache: {} read / {} write",
                    Self::format_tokens(self.cache_read_tokens),
                    Self::format_tokens(self.cache_write_tokens)
                ),
                TextStyle::dim(),
            ));
        }

        rows.push(UiNode::styled_text(
            format!("Requests: {}", self.request_count),
            TextStyle::default(),
        ));

        rows.push(UiNode::styled_text(
            format!("Cost: {}", self.format_cost()),
            TextStyle::color(TuiColor::Warning),
        ));

        rows.push(UiNode::styled_text(
            format!("Duration: {}", self.format_duration()),
            TextStyle::dim(),
        ));

        if self.lines_added > 0 || self.lines_removed > 0 {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(
                    format!("+{}", self.lines_added),
                    TextStyle::color(TuiColor::Success),
                ),
                UiNode::text(" "),
                UiNode::styled_text(
                    format!("-{}", self.lines_removed),
                    TextStyle::color(TuiColor::Error),
                ),
            ]));
        }

        UiNode::column(rows)
    }
}

/// 推理努力级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortLevel {
    /// 低努力（快速、简短）。
    Low,
    /// 中等努力。
    Medium,
    /// 高努力。
    High,
    /// 最大努力（最详细）。
    Max,
}

impl EffortLevel {
    /// 返回显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            EffortLevel::Low => "low",
            EffortLevel::Medium => "medium",
            EffortLevel::High => "high",
            EffortLevel::Max => "max",
        }
    }

    /// 返回符号。
    pub fn symbol(self) -> &'static str {
        match self {
            EffortLevel::Low => "▽",
            EffortLevel::Medium => "◇",
            EffortLevel::High => "△",
            EffortLevel::Max => "★",
        }
    }

    /// 从字符串解析。
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "low" => Some(EffortLevel::Low),
            "medium" => Some(EffortLevel::Medium),
            "high" => Some(EffortLevel::High),
            "max" => Some(EffortLevel::Max),
            _ => None,
        }
    }
}

/// 速率限制状态。
#[derive(Debug, Clone, Default)]
pub struct RateLimitState {
    /// 5 小时使用百分比。
    pub five_hour_percentage: Option<f64>,
    /// 5 小时重置时间。
    pub five_hour_resets_at: Option<String>,
    /// 7 天使用百分比。
    pub seven_day_percentage: Option<f64>,
    /// 7 天重置时间。
    pub seven_day_resets_at: Option<String>,
}

impl RateLimitState {
    /// 创建空速率限制状态。
    pub fn new() -> Self {
        Self {
            five_hour_percentage: None,
            five_hour_resets_at: None,
            seven_day_percentage: None,
            seven_day_resets_at: None,
        }
    }

    /// 是否有速率限制信息。
    pub fn has_info(&self) -> bool {
        self.five_hour_percentage.is_some() || self.seven_day_percentage.is_some()
    }

    /// 渲染速率限制指示器。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        if let Some(pct) = self.five_hour_percentage {
            let style = if pct > 80.0 {
                TextStyle::color(TuiColor::Error)
            } else if pct > 50.0 {
                TextStyle::color(TuiColor::Warning)
            } else {
                TextStyle::dim()
            };
            parts.push(UiNode::styled_text(format!("5h:{:.0}%", pct), style));
        }

        if let Some(pct) = self.seven_day_percentage {
            let style = if pct > 80.0 {
                TextStyle::color(TuiColor::Error)
            } else if pct > 50.0 {
                TextStyle::color(TuiColor::Warning)
            } else {
                TextStyle::dim()
            };
            parts.push(UiNode::styled_text(format!("7d:{:.0}%", pct), style));
        }

        if parts.is_empty() {
            UiNode::text("")
        } else {
            UiNode::row(parts)
        }
    }
}

/// 上下文窗口状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ContextWindowState {
    /// 当前使用 token 数。
    pub used_tokens: u64,
    /// 最大 token 数。
    pub max_tokens: u64,
    /// 模型名称。
    pub model: String,
}

impl ContextWindowState {
    /// 创建上下文窗口状态。
    pub fn new(model: impl Into<String>, max_tokens: u64) -> Self {
        Self {
            used_tokens: 0,
            max_tokens,
            model: model.into(),
        }
    }

    /// 更新使用量。
    pub fn update(&mut self, used_tokens: u64) {
        self.used_tokens = used_tokens;
    }

    /// 获取使用百分比。
    pub fn usage_percentage(&self) -> f64 {
        if self.max_tokens == 0 {
            0.0
        } else {
            (self.used_tokens as f64 / self.max_tokens as f64) * 100.0
        }
    }

    /// 获取剩余百分比。
    pub fn remaining_percentage(&self) -> f64 {
        100.0 - self.usage_percentage()
    }

    /// 是否接近上限（>80%）。
    pub fn is_near_limit(&self) -> bool {
        self.usage_percentage() > 80.0
    }

    /// 格式化 token 数量。
    pub fn format_tokens(&self) -> String {
        let used = CostTracker::format_tokens(self.used_tokens);
        let max = CostTracker::format_tokens(self.max_tokens);
        format!("{used}/{max}")
    }

    /// 渲染上下文窗口指示器。
    pub fn render(&self) -> UiNode {
        let percentage = self.usage_percentage();
        let is_warning = self.is_near_limit();

        let bar_width = 20;
        let filled = ((percentage / 100.0) * bar_width as f64) as usize;
        let empty = bar_width - filled;

        let bar: String = "█".repeat(filled) + &"░".repeat(empty);
        let style = if is_warning {
            TextStyle::color(TuiColor::Warning)
        } else {
            TextStyle::color(TuiColor::Success)
        };

        UiNode::row(vec![
            UiNode::styled_text(format!("{}: ", self.model), TextStyle::dim()),
            UiNode::styled_text(bar, style),
            UiNode::styled_text(format!(" {:.0}%", percentage), TextStyle::default()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_tracker_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let tracker = CostTracker::new("gpt-4");
        assert_eq!(tracker.input_tokens, 0);
        assert_eq!(tracker.output_tokens, 0);
        assert_eq!(tracker.total_cost, 0.0);
        assert_eq!(tracker.request_count, 0);
    }

    #[test]
    fn cost_tracker_record_request() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.record_request(1000, 500, 2000);
        assert_eq!(tracker.input_tokens, 1000);
        assert_eq!(tracker.output_tokens, 500);
        assert_eq!(tracker.request_count, 1);
        assert!(tracker.total_cost > 0.0);
    }

    #[test]
    fn cost_tracker_format_tokens() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(CostTracker::format_tokens(500), "500");
        assert_eq!(CostTracker::format_tokens(1500), "1.5K");
        assert_eq!(CostTracker::format_tokens(1500000), "1.5M");
    }

    #[test]
    fn cost_tracker_format_cost() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.total_cost = 0.005;
        assert_eq!(tracker.format_cost(), "$0.0050");

        tracker.total_cost = 0.05;
        assert_eq!(tracker.format_cost(), "$0.050");

        tracker.total_cost = 1.50;
        assert_eq!(tracker.format_cost(), "$1.50");
    }

    #[test]
    fn cost_tracker_format_duration() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.total_duration_ms = 5000;
        assert_eq!(tracker.format_duration(), "5s");

        tracker.total_duration_ms = 65000;
        assert_eq!(tracker.format_duration(), "1m5s");

        tracker.total_duration_ms = 3665000;
        assert_eq!(tracker.format_duration(), "1h1m");
    }

    #[test]
    fn cost_tracker_total_tokens() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.input_tokens = 1000;
        tracker.output_tokens = 500;
        assert_eq!(tracker.total_tokens(), 1500);
    }

    #[test]
    fn cost_tracker_render_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.record_request(1000, 500, 2000);
        let node = tracker.render_summary();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("tokens"));
    }

    #[test]
    fn cost_tracker_render_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut tracker = CostTracker::new("gpt-4");
        tracker.record_request(1000, 500, 2000);
        tracker.record_lines(10, 5);
        let node = tracker.render_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("Model: gpt-4"));
        assert!(output.contains("Requests: 1"));
    }

    #[test]
    fn context_window_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ContextWindowState::new("gpt-4", 128000);
        assert_eq!(state.used_tokens, 0);
        assert_eq!(state.max_tokens, 128000);
        assert_eq!(state.usage_percentage(), 0.0);
    }

    #[test]
    fn context_window_update() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ContextWindowState::new("gpt-4", 128000);
        state.update(64000);
        assert_eq!(state.used_tokens, 64000);
        assert!((state.usage_percentage() - 50.0).abs() < 0.01);
    }

    #[test]
    fn context_window_near_limit() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ContextWindowState::new("gpt-4", 128000);
        state.update(110000);
        assert!(state.is_near_limit());
    }

    #[test]
    fn context_window_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ContextWindowState::new("gpt-4", 128000);
        state.update(64000);
        let node = state.render();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("gpt-4"));
        assert!(output.contains("50%"));
    }

    #[test]
    fn notice_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let notice = Notice::new(NoticeLevel::Info, "test message");
        assert_eq!(notice.level, NoticeLevel::Info);
        assert_eq!(notice.message, "test message");
    }

    #[test]
    fn notice_level_style() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(NoticeLevel::Info.prefix(), "info");
        assert_eq!(NoticeLevel::Success.prefix(), "ok");
        assert_eq!(NoticeLevel::Warning.prefix(), "warn");
        assert_eq!(NoticeLevel::Error.prefix(), "error");
    }

    #[test]
    fn notices_view_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let notices = vec![
            Notice::new(NoticeLevel::Info, "info message"),
            Notice::new(NoticeLevel::Error, "error message"),
        ];
        let node = notices_view(&notices);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("info message"));
        assert!(output.contains("error message"));
    }

    #[test]
    fn status_bar_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = StatusBarState {
            model: "gpt-4".to_string(),
            permission: "Ask".to_string(),
            cwd: "/home/user".to_string(),
            slow_operations: vec!["test op".to_string()],
            effort: Some(EffortLevel::Medium),
            rate_limit: RateLimitState::new(),
            session_name: None,
            context_percentage: Some(35.0),
        };
        let node = status_bar(&state);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("gpt-4"));
        assert!(output.contains("Ask"));
    }

    // ── Effort Level Tests ──

    #[test]
    fn effort_level_display_names() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(EffortLevel::Low.display_name(), "low");
        assert_eq!(EffortLevel::Medium.display_name(), "medium");
        assert_eq!(EffortLevel::High.display_name(), "high");
        assert_eq!(EffortLevel::Max.display_name(), "max");
    }

    #[test]
    fn effort_level_symbols() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(EffortLevel::Low.symbol(), "▽");
        assert_eq!(EffortLevel::Medium.symbol(), "◇");
        assert_eq!(EffortLevel::High.symbol(), "△");
        assert_eq!(EffortLevel::Max.symbol(), "★");
    }

    #[test]
    fn effort_level_parse() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(EffortLevel::parse("low"), Some(EffortLevel::Low));
        assert_eq!(EffortLevel::parse("HIGH"), Some(EffortLevel::High));
        assert_eq!(EffortLevel::parse("unknown"), None);
    }

    // ── Rate Limit Tests ──

    #[test]
    fn rate_limit_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let rl = RateLimitState::new();
        assert!(!rl.has_info());
    }

    #[test]
    fn rate_limit_with_data() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut rl = RateLimitState::new();
        rl.five_hour_percentage = Some(45.0);
        assert!(rl.has_info());
    }

    #[test]
    fn rate_limit_render_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let rl = RateLimitState::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&rl.render());
        assert!(output.is_empty() || output.trim().is_empty());
    }

    #[test]
    fn rate_limit_render_warning() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut rl = RateLimitState::new();
        rl.five_hour_percentage = Some(75.0);
        rl.seven_day_percentage = Some(30.0);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&rl.render());
        assert!(output.contains("5h:75%"));
        assert!(output.contains("7d:30%"));
    }

    #[test]
    fn status_bar_with_effort_and_context() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = StatusBarState {
            model: "claude-sonnet".to_string(),
            permission: "Allow".to_string(),
            cwd: "/project".to_string(),
            slow_operations: vec![],
            effort: Some(EffortLevel::High),
            rate_limit: RateLimitState::new(),
            session_name: Some("my-session".to_string()),
            context_percentage: Some(42.0),
        };
        let node = status_bar(&state);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("claude-sonnet"));
        assert!(output.contains("ctx:42%"));
        assert!(output.contains("my-session"));
    }
}
