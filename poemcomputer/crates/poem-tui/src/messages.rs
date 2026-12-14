use crate::{DiffLine, TextStyle, TuiColor, TuiError, UiNode, VirtualListState, diff_view};
use poem_i18n::t;
use poem_protocol::{ContentBlock, QueryEvent};
use std::time::{Duration, Instant};

/// 消息角色。
///
/// 角色覆盖用户、助手、工具、思考和系统块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    /// 用户消息。
    User,
    /// 助手消息。
    Assistant,
    /// 工具消息。
    Tool,
    /// 思考消息。
    Thinking,
    /// 系统消息。
    System,
}

impl MessageRole {
    /// 返回角色前缀。
    ///
    /// 返回值用于消息区快照。
    pub fn prefix(self) -> &'static str {
        match self {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
            MessageRole::Thinking => "thinking",
            MessageRole::System => "system",
        }
    }
}

/// 消息块。
///
/// 消息块覆盖 markdown、code、diff、tool 和 thinking 展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBlock {
    /// Markdown 文本。
    Markdown(String),
    /// 代码块。
    Code {
        /// 语言。
        language: String,
        /// 代码文本。
        code: String,
    },
    /// Diff 块。
    Diff {
        /// 文件路径。
        file_path: String,
        /// Diff 行。
        lines: Vec<DiffLine>,
    },
    /// 工具块。
    Tool {
        /// 工具名。
        name: String,
        /// 工具状态。
        status: String,
    },
    /// 思考块。
    Thinking(String),
    /// 错误块。
    Error(String),
}

/// 消息项。
///
/// 消息项保存角色和块内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageItem {
    /// 消息角色。
    pub role: MessageRole,
    /// 消息块。
    pub block: MessageBlock,
}

impl MessageItem {
    /// 创建消息项。
    ///
    /// `role` 是角色；`block` 是内容块。
    pub fn new(role: MessageRole, block: MessageBlock) -> Self {
        Self { role, block }
    }
}

/// 消息区状态。
///
/// 状态保存消息、滚动窗口、取消和超时。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagesState {
    /// 消息列表。
    pub messages: Vec<MessageItem>,
    /// 滚动偏移。
    pub offset: usize,
    /// 可见行数。
    pub visible_rows: usize,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
}

impl MessagesState {
    /// 创建消息区状态。
    ///
    /// `visible_rows` 是可见行数。
    pub fn new(visible_rows: usize) -> Result<Self, TuiError> {
        if visible_rows == 0 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.messageAreaVisibleRowsMustBePositive"),
            });
        }
        Ok(Self {
            messages: Vec::new(),
            offset: 0,
            visible_rows,
            cancelled: false,
            timeout: Duration::from_secs(2),
        })
    }

    /// 添加消息。
    ///
    /// `message` 是消息项；函数只写内存状态。
    pub fn push(&mut self, message: MessageItem) {
        self.messages.push(message);
    }

    /// 向下滚动。
    ///
    /// 返回值是新偏移。
    pub fn scroll_down(&mut self) -> usize {
        let max = self.messages.len().saturating_sub(self.visible_rows);
        self.offset = (self.offset + 1).min(max);
        self.offset
    }

    /// 向上滚动。
    ///
    /// 返回值是新偏移。
    pub fn scroll_up(&mut self) -> usize {
        self.offset = self.offset.saturating_sub(1);
        self.offset
    }

    /// 渲染消息区。
    ///
    /// 返回值包含可见消息的离屏节点。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.messageRenderCancelled"),
            });
        }
        let started_at = Instant::now();
        let list = VirtualListState {
            items: self.messages.clone(),
            offset: self.offset,
            visible_rows: self.visible_rows,
        };
        let mut rows = Vec::new();
        for message in list.visible_items() {
            rows.push(render_message(message));
            if started_at.elapsed() > self.timeout {
                return Err(TuiError::InvalidInput {
                    reason: t("tui.error.messageRenderTimedOut"),
                });
            }
        }
        Ok(UiNode::column(rows))
    }
}

/// 渲染消息项。
///
/// `message` 是消息项；返回值保留角色前缀和块格式。
/// 对于 Assistant 角色，不显示 `assistant:` 前缀，直接输出内容，提升用户体验。
pub fn render_message(message: &MessageItem) -> UiNode {
    let prefix = message.role.prefix();
    let is_assistant = message.role == MessageRole::Assistant;

    match &message.block {
        MessageBlock::Markdown(markdown) => {
            if is_assistant {
                // Assistant 直接显示内容，不添加前缀
                UiNode::column(
                    render_markdown(markdown)
                        .into_iter()
                        .map(UiNode::text)
                        .collect(),
                )
            } else {
                UiNode::column(
                    render_markdown(markdown)
                        .into_iter()
                        .map(|line| UiNode::text(format!("{prefix}: {line}")))
                        .collect(),
                )
            }
        }
        MessageBlock::Code { language, code } => UiNode::column(vec![
            UiNode::styled_text(format!("{prefix}: ```{language}"), TextStyle::dim()),
            UiNode::text(code.clone()),
            UiNode::styled_text("```", TextStyle::dim()),
        ]),
        MessageBlock::Diff { file_path, lines } => UiNode::column(vec![
            UiNode::text(format!("{prefix}: diff")),
            diff_view(file_path, lines),
        ]),
        MessageBlock::Tool { name, status } => UiNode::styled_text(
            format!("{prefix}: {name} {status}"),
            TextStyle::color(TuiColor::Suggestion),
        ),
        MessageBlock::Thinking(text) => {
            UiNode::styled_text(format!("{prefix}: {text}"), TextStyle::dim())
        }
        MessageBlock::Error(text) => UiNode::styled_text(
            format!("{prefix}: error: {text}"),
            TextStyle::color(TuiColor::Error),
        ),
    }
}

/// 渲染 Markdown 文本。
///
/// `markdown` 是输入文本；返回值执行最小标题和列表转换。
pub fn render_markdown(markdown: &str) -> Vec<String> {
    markdown
        .lines()
        .map(|line| {
            if let Some(title) = line.strip_prefix("# ") {
                title.to_uppercase()
            } else if let Some(item) = line.strip_prefix("- ") {
                format!("• {item}")
            } else {
                line.to_string()
            }
        })
        .collect()
}

/// 将 core 查询事件转换为 TUI 消息项。
///
/// `events` 是 core 输出事件；返回值是消息区可渲染条目。
/// 函数只转换内存数据，不执行工具、不读取 transcript，也不接管真实终端。
pub fn query_events_to_messages(events: &[QueryEvent]) -> Vec<MessageItem> {
    let mut messages = Vec::new();
    for event in events {
        match event {
            QueryEvent::AssistantDelta { text } => messages.push(MessageItem::new(
                MessageRole::Assistant,
                MessageBlock::Markdown(text.clone()),
            )),
            QueryEvent::Message { message } => {
                for block in &message.content {
                    match block {
                        ContentBlock::Text { text } => messages.push(MessageItem::new(
                            MessageRole::Assistant,
                            MessageBlock::Markdown(text.clone()),
                        )),
                        ContentBlock::ToolUse { name, .. } => messages.push(MessageItem::new(
                            MessageRole::Tool,
                            MessageBlock::Tool {
                                name: name.clone(),
                                status: "requested".to_string(),
                            },
                        )),
                        ContentBlock::ToolResult {
                            content, is_error, ..
                        } => messages.push(MessageItem::new(
                            MessageRole::Tool,
                            MessageBlock::Tool {
                                name: "result".to_string(),
                                status: if *is_error {
                                    poem_i18n::t_with_params(
                                        "tui.text.90aaa755e3d1",
                                        &[("p0", &format!("{content}"))],
                                    )
                                } else {
                                    poem_i18n::t_with_params(
                                        "tui.text.461a296ece5b",
                                        &[("p0", &format!("{content}"))],
                                    )
                                },
                            },
                        )),
                        ContentBlock::ToolResultBlocks {
                            content, is_error, ..
                        } => messages.push(MessageItem::new(
                            MessageRole::Tool,
                            MessageBlock::Tool {
                                name: "result".to_string(),
                                status: if *is_error {
                                    poem_i18n::t_with_params(
                                        "tui.text.90aaa755e3d1",
                                        &[(
                                            "p0",
                                            &format!("{}", tool_result_blocks_summary(content)),
                                        )],
                                    )
                                } else {
                                    poem_i18n::t_with_params(
                                        "tui.text.461a296ece5b",
                                        &[(
                                            "p0",
                                            &format!("{}", tool_result_blocks_summary(content)),
                                        )],
                                    )
                                },
                            },
                        )),
                        ContentBlock::Image { media_type, .. } => messages.push(MessageItem::new(
                            MessageRole::Assistant,
                            MessageBlock::Markdown(format!("[image:{media_type}]")),
                        )),
                        ContentBlock::Thinking { thinking, .. } => messages.push(MessageItem::new(
                            MessageRole::Thinking,
                            MessageBlock::Thinking(thinking.clone()),
                        )),
                        ContentBlock::Audio { media_type, .. }
                        | ContentBlock::Document { media_type, .. } => {
                            messages.push(MessageItem::new(
                                MessageRole::Assistant,
                                MessageBlock::Markdown(format!(
                                    "[{}:{media_type}]",
                                    if media_type.starts_with("audio/") {
                                        "audio"
                                    } else {
                                        "document"
                                    }
                                )),
                            ))
                        }
                    }
                }
            }
            QueryEvent::ToolStarted { tool_use } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: tool_use.name.clone(),
                    status: "running".to_string(),
                },
            )),
            QueryEvent::ToolProgress { message, .. } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: "progress".to_string(),
                    status: message.clone(),
                },
            )),
            QueryEvent::ToolFinished { result } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: "finished".to_string(),
                    status: if result.is_error {
                        poem_i18n::t_with_params(
                            "tui.text.90aaa755e3d1",
                            &[("p0", &format!("{}", result.content))],
                        )
                    } else {
                        poem_i18n::t_with_params(
                            "tui.text.461a296ece5b",
                            &[("p0", &format!("{}", result.content))],
                        )
                    },
                },
            )),
            QueryEvent::ToolFailed { error, .. } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: "failed".to_string(),
                    status: error.clone(),
                },
            )),
            QueryEvent::PermissionRequested { request } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: request.tool_name.clone(),
                    status: poem_i18n::t_with_params(
                        "tui.text.07335a5daf30",
                        &[("p0", &format!("{}", request.reason))],
                    ),
                },
            )),
            QueryEvent::PermissionResolved { response } => messages.push(MessageItem::new(
                MessageRole::Tool,
                MessageBlock::Tool {
                    name: "permission".to_string(),
                    status: response.behavior.as_str().to_string(),
                },
            )),
            QueryEvent::SandboxPermissionRequested { request } => {
                let status = if let Some(worker_name) = &request.worker_name {
                    poem_i18n::t_with_params(
                        "tui.text.6ffc74e9ce56",
                        &[
                            ("p0", &format!("{}", request.host)),
                            ("p1", &format!("{worker_name}")),
                        ],
                    )
                } else {
                    poem_i18n::t_with_params(
                        "tui.text.67800f58ebc8",
                        &[("p0", &format!("{}", request.host))],
                    )
                };
                messages.push(MessageItem::new(
                    MessageRole::System,
                    MessageBlock::Tool {
                        name: "sandbox".to_string(),
                        status,
                    },
                ));
            }
            QueryEvent::SandboxPermissionResolved { response } => {
                let mut status = if response.allow {
                    poem_i18n::t_with_params(
                        "tui.text.b61e1931e119",
                        &[("p0", &format!("{}", response.host))],
                    )
                } else {
                    poem_i18n::t_with_params(
                        "tui.text.3287f5174b63",
                        &[("p0", &format!("{}", response.host))],
                    )
                };
                if response.persist_to_settings {
                    status.push_str(" persisted");
                }
                messages.push(MessageItem::new(
                    MessageRole::System,
                    MessageBlock::Tool {
                        name: "sandbox".to_string(),
                        status,
                    },
                ));
            }
            QueryEvent::Usage {
                input_tokens,
                output_tokens,
            } => messages.push(MessageItem::new(
                MessageRole::Thinking,
                MessageBlock::Thinking(format!(
                    "usage input={input_tokens} output={output_tokens}"
                )),
            )),
            QueryEvent::TraceStarted { .. }
            | QueryEvent::Started { .. }
            | QueryEvent::Finished { .. } => {}
            QueryEvent::ThinkingDelta { thinking } => messages.push(MessageItem::new(
                MessageRole::Thinking,
                MessageBlock::Thinking(thinking.clone()),
            )),
            QueryEvent::Transition { .. }
            | QueryEvent::ContextCompacted { .. }
            | QueryEvent::CompactBoundary { .. }
            | QueryEvent::LegacyAttachment { .. } => {}
            QueryEvent::Ping => {}
            QueryEvent::Error {
                error_type,
                message,
            } => messages.push(MessageItem::new(
                MessageRole::System,
                MessageBlock::Error(format!("{error_type}: {message}")),
            )),
        }
    }
    messages
}

/// 将结构化 tool_result content blocks 渲染为 TUI 状态摘要。
///
/// `blocks` 是工具结果内部 content blocks；返回值用于避免结构化引用在 UI 中丢失。
fn tool_result_blocks_summary(blocks: &[poem_protocol::ToolResultContentBlock]) -> String {
    blocks
        .iter()
        .map(|block| match block {
            poem_protocol::ToolResultContentBlock::Text { text } => {
                format!("text:{}", text.len())
            }
            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                format!("tool_reference:{tool_name}")
            }
            poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                format!("image:{media_type}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
