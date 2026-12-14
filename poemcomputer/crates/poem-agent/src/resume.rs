//! AgentTool子代理恢复准备模块。
//!
//! 本模块镜像TypeScript `tools/AgentTool/resumeAgent.ts` 中的确定性脚本准备逻辑，
//! 在调用 `runAgent` 之前：清理边链消息、重构输入提示消息，并保持运行时执行对调用方的失败封闭。
//!
//! 文件名称：resume.rs
//! 作者：JensenLi
//! 时间：2026/6

// 测试辅助类型仅在单元测试编译时导入，避免污染生产构建。
#[cfg(test)]
use poem_protocol::ToolUseId;
// 消息协议类型：用于识别角色、工具调用、工具结果和思考内容。
use poem_protocol::{ContentBlock, Message, MessageRole, ToolResultContentBlock};
// 有序集合保证恢复状态和替换记录具有稳定、可重复的遍历顺序。
use std::collections::{BTreeMap, BTreeSet};
// 路径类型用于校验恢复工作树并保留调用方提供的路径。
use std::path::{Path, PathBuf};

/// 持久化输出标记。
const PERSISTED_OUTPUT_TAG: &str = "<persisted-output>";

/// 内容替换记录。
///
/// 可序列化的TypeScript `ContentReplacementRecord` 条目，记录单个替换决策。
/// Rust恢复路径以失败封闭方式接受未来的记录类型：仅应用 `kind: "tool-result"`
/// 且具有脚本可见候选 `toolUseId` 的记录。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContentReplacementRecord {
    /// 记录类型（如 "tool-result"）。
    pub kind: String,
    /// 工具使用ID。
    #[serde(rename = "toolUseId", default, skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
    /// 替换内容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

impl ContentReplacementRecord {
    /// 创建工具结果替换记录。
    ///
    /// # 参数
    /// - `tool_use_id`: 工具使用ID
    /// - `replacement`: 替换内容
    ///
    /// # 返回值
    /// 新的ContentReplacementRecord实例
    pub fn tool_result(tool_use_id: impl Into<String>, replacement: impl Into<String>) -> Self {
        Self {
            kind: "tool-result".to_string(),
            tool_use_id: Some(tool_use_id.into()),
            replacement: Some(replacement.into()),
        }
    }
}

/// 内容替换状态。
///
/// 为恢复的子代理重构的TypeScript `ContentReplacementState`。
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct ContentReplacementState {
    /// 已见ID集合。
    pub seen_ids: BTreeSet<String>,
    /// ID到替换内容的映射。
    pub replacements: BTreeMap<String, String>,
}

/// 恢复的后台子代理的准备输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumePromptMessages {
    /// 经过TypeScript等效清理后的脚本消息。
    pub resumed_messages: Vec<Message>,
    /// 传递给 `runAgent` 的消息：清理后的脚本加上新的用户恢复提示。
    pub prompt_messages: Vec<Message>,
}

/// 恢复的AgentTool工作树决策结果。
///
/// TypeScript `resumeAgentBackground` 在重新进入子代理运行时之前，
/// 最佳尝试检查元数据 `worktreePath`：现有目录会被复用且其mtime会被调用者更新，
/// 而缺失路径、文件和缺失元数据会回退到父cwd。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumedWorktreeDecision {
    /// 用作恢复子代理cwd的目录。
    pub worktree_path: Option<PathBuf>,
    /// 调用者在启动前是否应该更新目录mtime。
    pub should_touch_mtime: bool,
    /// 当元数据无法产生可复用工作树时的诊断原因。
    pub fallback_reason: Option<ResumedWorktreeFallback>,
}

/// 恢复工作树回退到父cwd的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumedWorktreeFallback {
    /// 元数据中没有工作树路径。
    MissingMetadata,
    /// 路径存在但不是目录。
    NotDirectory,
    /// 元数据路径无法获取状态。
    Inaccessible,
}

/// 解析TypeScript AgentTool恢复工作树元数据（不启动运行时）。
///
/// 镜像TypeScript `resumeAgentBackground` 的确定性部分：
///
/// - `meta?.worktreePath` 缺失 -> 使用父cwd
/// - 现有目录 -> 复用它并在启动前更新mtime
/// - 现有非目录 -> 使用父cwd
/// - stat失败 -> 使用父cwd
///
/// # 参数
/// - `worktree_path`: 可选的工作树路径
///
/// # 返回值
/// 包含决策结果的ResumedWorktreeDecision结构体
pub fn resolve_resumed_worktree_path(
    worktree_path: Option<impl AsRef<Path>>,
) -> ResumedWorktreeDecision {
    // 检查是否有工作树路径
    let Some(worktree_path) = worktree_path else {
        return ResumedWorktreeDecision {
            worktree_path: None,
            should_touch_mtime: false,
            fallback_reason: Some(ResumedWorktreeFallback::MissingMetadata),
        };
    };

    let path = worktree_path.as_ref();

    // 尝试获取路径元数据
    match std::fs::metadata(path) {
        // 成功获取且是目录：复用该目录
        Ok(metadata) if metadata.is_dir() => ResumedWorktreeDecision {
            worktree_path: Some(path.to_path_buf()),
            should_touch_mtime: true,
            fallback_reason: None,
        },
        // 路径存在但不是目录
        Ok(_) => ResumedWorktreeDecision {
            worktree_path: None,
            should_touch_mtime: false,
            fallback_reason: Some(ResumedWorktreeFallback::NotDirectory),
        },
        // 无法访问路径
        Err(_) => ResumedWorktreeDecision {
            worktree_path: None,
            should_touch_mtime: false,
            fallback_reason: Some(ResumedWorktreeFallback::Inaccessible),
        },
    }
}

/// 准备恢复子代理的消息（不启动运行时）。
///
/// 遵循TypeScript `resumeAgentBackground`：
///
/// 1. `filterUnresolvedToolUses` - 过滤未解析的工具使用
/// 2. `filterOrphanedThinkingOnlyMessages` - 过滤孤立的思考消息
/// 3. `filterWhitespaceOnlyAssistantMessages` - 过滤空白助手消息
/// 4. 追加 `createUserMessage({ content: prompt })` - 添加新的用户提示
///
/// # 参数
/// - `transcript_messages`: 脚本消息数组
/// - `prompt`: 恢复提示文本
///
/// # 返回值
/// 包含恢复消息和提示消息的ResumePromptMessages结构体
pub fn prepare_resume_prompt_messages(
    transcript_messages: &[Message],
    prompt: impl Into<String>,
) -> ResumePromptMessages {
    // 按顺序应用过滤器
    let resumed_messages = filter_whitespace_only_assistant_messages(
        filter_orphaned_thinking_only_messages(filter_unresolved_tool_uses(transcript_messages)),
    );

    // 复制清理后的消息并添加新的用户提示
    let mut prompt_messages = resumed_messages.clone();
    prompt_messages.push(Message::text(MessageRole::User, prompt.into()));

    ResumePromptMessages {
        resumed_messages,
        prompt_messages,
    }
}

/// 重构内容替换状态（对应TypeScript `reconstructContentReplacementState`）。
///
/// 从已清理的边链脚本和持久化替换记录重建确定性替换状态。
/// 脚本中的候选工具结果被标记为已见，以便之前未替换的内容在恢复时保持冻结。
/// 对于不再出现在恢复脚本中的ID，其替换记录会被忽略，因为它们无法安全地重新应用。
///
/// # 参数
/// - `resumed_messages`: 恢复的消息数组
/// - `sidechain_records`: 边链替换记录数组
/// - `inherited_replacements`: 可选的继承替换映射
///
/// # 返回值
/// 重构后的ContentReplacementState状态
pub fn reconstruct_content_replacement_state(
    resumed_messages: &[Message],
    sidechain_records: &[ContentReplacementRecord],
    inherited_replacements: Option<&BTreeMap<String, String>>,
) -> ContentReplacementState {
    // 收集候选工具结果ID
    let candidate_ids = collect_candidate_tool_result_ids(resumed_messages);

    // 初始化状态：将候选ID标记为已见
    let mut state = ContentReplacementState {
        seen_ids: candidate_ids.clone(),
        replacements: BTreeMap::new(),
    };

    // 应用边链替换记录
    for record in sidechain_records {
        // 只处理 tool-result 类型的记录
        if record.kind != "tool-result" {
            continue;
        }

        let (Some(tool_use_id), Some(replacement)) =
            (record.tool_use_id.as_deref(), record.replacement.as_deref())
        else {
            continue;
        };

        // 只有候选ID存在于脚本中才应用替换
        if candidate_ids.contains(tool_use_id) {
            state
                .replacements
                .insert(tool_use_id.to_string(), replacement.to_string());
        }
    }

    // 应用继承的替换（填充间隙）
    if let Some(inherited_replacements) = inherited_replacements {
        for (tool_use_id, replacement) in inherited_replacements {
            // 只为候选ID添加且未被边链记录覆盖的替换
            if candidate_ids.contains(tool_use_id) && !state.replacements.contains_key(tool_use_id)
            {
                state
                    .replacements
                    .insert(tool_use_id.clone(), replacement.clone());
            }
        }
    }

    state
}

/// 对应 TypeScript `reconstructForSubagentResume` 的子代理恢复入口。
///
/// 父替换状态缺失时返回 `None`，表示关闭该能力并保持无操作行为；
/// 父状态存在时，用父运行中继承但未作为新边链记录持久化的替换填补缺口。
///
/// # 参数
/// - `parent_state`：父代理已有的替换状态；缺失时不启用重构。
/// - `resumed_messages`：过滤后的恢复消息，用于确定仍然存在的工具结果。
/// - `sidechain_records`：恢复过程中持久化的边链替换记录。
///
/// # 返回值
/// 父状态存在时返回重构后的替换状态，否则返回 `None`。
pub fn reconstruct_for_subagent_resume(
    parent_state: Option<&ContentReplacementState>,
    resumed_messages: &[Message],
    sidechain_records: &[ContentReplacementRecord],
) -> Option<ContentReplacementState> {
    let parent_state = parent_state?;
    Some(reconstruct_content_replacement_state(
        resumed_messages,
        sidechain_records,
        Some(&parent_state.replacements),
    ))
}

/// 对应 TS 的 `filterUnresolvedToolUses`。
///
/// 仅当助手消息中的所有 `tool_use` 块都未解析时才移除该消息。
/// 混合文本或已解析的工具调用保持不变，以匹配 TS 行为并避免伪造工具结果。
pub fn filter_unresolved_tool_uses(messages: &[Message]) -> Vec<Message> {
    let mut tool_use_ids = BTreeSet::<String>::new();
    let mut tool_result_ids = BTreeSet::<String>::new();

    for message in messages {
        if !matches!(message.role, MessageRole::User | MessageRole::Assistant) {
            continue;
        }
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    tool_use_ids.insert(id.as_str().to_string());
                }
                ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                    tool_result_ids.insert(tool_use_id.as_str().to_string());
                }
                _ => {}
            }
        }
    }

    // 先收集所有工具调用及其结果，再计算没有对应结果的调用。
    let unresolved_ids = tool_use_ids
        .difference(&tool_result_ids)
        .cloned()
        .collect::<BTreeSet<_>>();
    // 没有未解析调用时不复制过滤流程，直接保留原始消息顺序。
    if unresolved_ids.is_empty() {
        return messages.to_vec();
    }

    messages
        .iter()
        .filter(|message| {
            if message.role != MessageRole::Assistant {
                return true;
            }
            let tool_use_block_ids = message
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ToolUse { id, .. } => Some(id.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            // 没有工具调用的助手消息（例如普通文本）不应被过滤。
            if tool_use_block_ids.is_empty() {
                return true;
            }
            // 仅当该消息中的每个工具调用都未解析时才删除；混合消息必须保留。
            !tool_use_block_ids
                .iter()
                .all(|id| unresolved_ids.contains(*id))
        })
        .cloned()
        .collect()
}

/// 对应 TS 的 `filterOrphanedThinkingOnlyMessages`。
///
/// 当前 Rust 协议不携带 Anthropic 的 `message.id` 字段，
/// 因此对助手分块而言，每条仅含思考内容的助手消息都会被视为孤立消息。
/// 协议消息将来加入该 ID 后，此函数应保留可与非思考内容合并的同 ID 思考分块。
pub fn filter_orphaned_thinking_only_messages(messages: Vec<Message>) -> Vec<Message> {
    messages
        .into_iter()
        .filter(|message| {
            if message.role != MessageRole::Assistant || message.content.is_empty() {
                return true;
            }
            !message
                .content
                .iter()
                .all(|block| matches!(block, ContentBlock::Thinking { .. }))
        })
        .collect()
}

/// 对应 TS 的 `filterWhitespaceOnlyAssistantMessages`。
///
/// 删除内容仅为空白文本的助手消息，然后合并
/// 删除操作会合并相邻的用户消息，使发送给 API 的消息序列
/// 保持角色交替。
pub fn filter_whitespace_only_assistant_messages(messages: Vec<Message>) -> Vec<Message> {
    let mut filtered = Vec::new();
    let mut changed = false;
    for message in messages {
        if is_whitespace_only_assistant_message(&message) {
            changed = true;
            continue;
        }
        filtered.push(message);
    }

    if !changed {
        return filtered;
    }

    let mut merged = Vec::<Message>::new();
    for message in filtered {
        if message.role == MessageRole::User
            && let Some(previous) = merged.last_mut()
            && previous.role == MessageRole::User
        {
            previous.content.extend(message.content);
            previous.is_meta |= message.is_meta;
            continue;
        }
        merged.push(message);
    }
    merged
}

fn is_whitespace_only_assistant_message(message: &Message) -> bool {
    // 过滤器只接受文本块组成的空白助手消息；其他块即使看似空也不能丢弃。
    message.role == MessageRole::Assistant
        && !message.content.is_empty()
        && message.content.iter().all(|block| match block {
            ContentBlock::Text { text } => text.trim().is_empty(),
            _ => false,
        })
}

fn collect_candidate_tool_result_ids(messages: &[Message]) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    // 只扫描用户消息，因为工具结果由用户角色承载。
    for message in messages {
        if message.role != MessageRole::User {
            continue;
        }
        for block in &message.content {
            match block {
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    ..
                } if is_candidate_tool_result_content(content) => {
                    ids.insert(tool_use_id.as_str().to_string());
                }
                ContentBlock::ToolResultBlocks {
                    tool_use_id,
                    content,
                    ..
                } if is_candidate_tool_result_blocks(content) => {
                    ids.insert(tool_use_id.as_str().to_string());
                }
                _ => {}
            }
        }
    }
    ids
}

fn is_candidate_tool_result_content(content: &str) -> bool {
    // 空结果和已经持久化的占位输出都不能再次作为可替换候选。
    !content.trim().is_empty() && !content.starts_with(PERSISTED_OUTPUT_TAG)
}

fn is_candidate_tool_result_blocks(content: &[ToolResultContentBlock]) -> bool {
    if content.is_empty() {
        return false;
    }
    let mut has_non_empty_text = false;
    for block in content {
        match block {
            ToolResultContentBlock::Image { .. } => return false,
            ToolResultContentBlock::Text { text } => {
                has_non_empty_text |= !text.trim().is_empty();
            }
            ToolResultContentBlock::ToolReference { .. } => {}
        }
    }
    has_non_empty_text
        || content
            .iter()
            .any(|block| matches!(block, ToolResultContentBlock::ToolReference { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> ToolUseId {
        ToolUseId::new(value).unwrap()
    }

    fn assistant_text(text: &str) -> Message {
        Message::text(MessageRole::Assistant, text)
    }

    fn user_text(text: &str) -> Message {
        Message::text(MessageRole::User, text)
    }

    fn assistant_tool_use(tool_id: &str) -> Message {
        Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: id(tool_id),
                name: "Read".to_string(),
                input_json: "{}".to_string(),
            }],
        )
    }

    fn user_tool_result(tool_id: &str) -> Message {
        Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: id(tool_id),
                content: "done".to_string(),
                is_error: false,
            }],
        )
    }

    fn user_tool_result_blocks(tool_id: &str, content: Vec<ToolResultContentBlock>) -> Message {
        Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResultBlocks {
                tool_use_id: id(tool_id),
                content,
                is_error: false,
            }],
        )
    }

    #[test]
    fn resumed_worktree_resolution_reuses_existing_directory_and_requests_mtime_touch() {
        let root = std::env::temp_dir().join(format!(
            "poem_agent_resume_worktree_dir_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let decision = resolve_resumed_worktree_path(Some(&root));

        assert_eq!(
            decision,
            ResumedWorktreeDecision {
                worktree_path: Some(root.clone()),
                should_touch_mtime: true,
                fallback_reason: None,
            }
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resumed_worktree_resolution_falls_back_for_absent_file_or_inaccessible_metadata_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem_agent_resume_worktree_fallback_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let file_path = root.join("not-a-dir");
        std::fs::write(&file_path, "metadata pointed at a file").unwrap();
        let missing_path = root.join("missing-worktree");

        let missing_metadata: Option<&Path> = None;
        assert_eq!(
            resolve_resumed_worktree_path(missing_metadata),
            ResumedWorktreeDecision {
                worktree_path: None,
                should_touch_mtime: false,
                fallback_reason: Some(ResumedWorktreeFallback::MissingMetadata),
            }
        );
        assert_eq!(
            resolve_resumed_worktree_path(Some(&file_path)).fallback_reason,
            Some(ResumedWorktreeFallback::NotDirectory)
        );
        assert_eq!(
            resolve_resumed_worktree_path(Some(&missing_path)).fallback_reason,
            Some(ResumedWorktreeFallback::Inaccessible)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resume_prompt_filters_unresolved_tool_uses_like_ts_resume_agent() {
        let messages = vec![
            user_text("start"),
            assistant_tool_use("resolved"),
            user_tool_result("resolved"),
            assistant_tool_use("missing"),
            assistant_text("final"),
        ];

        let prepared = prepare_resume_prompt_messages(&messages, "continue");

        assert_eq!(prepared.resumed_messages.len(), 4);
        assert!(
            prepared
                .resumed_messages
                .contains(&assistant_tool_use("resolved"))
        );
        assert!(
            !prepared
                .resumed_messages
                .contains(&assistant_tool_use("missing"))
        );
        assert_eq!(
            prepared.prompt_messages.last().unwrap(),
            &user_text("continue")
        );
    }

    #[test]
    fn unresolved_filter_keeps_assistant_message_with_any_resolved_tool_use() {
        let mixed = Message::new(
            MessageRole::Assistant,
            vec![
                ContentBlock::ToolUse {
                    id: id("resolved"),
                    name: "Read".to_string(),
                    input_json: "{}".to_string(),
                },
                ContentBlock::ToolUse {
                    id: id("missing"),
                    name: "Read".to_string(),
                    input_json: "{}".to_string(),
                },
            ],
        );
        let messages = vec![mixed.clone(), user_tool_result("resolved")];

        assert_eq!(filter_unresolved_tool_uses(&messages), messages);
    }

    #[test]
    fn resume_prompt_filters_orphan_thinking_only_and_whitespace_assistant_then_merges_users() {
        let thinking_only = Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::Thinking {
                thinking: "hidden".to_string(),
                state: None,
            }],
        );
        let messages = vec![
            user_text("before"),
            assistant_text(" \n\t "),
            user_text("after"),
            thinking_only,
            assistant_text("visible"),
        ];

        let prepared = prepare_resume_prompt_messages(&messages, "resume now");

        assert_eq!(prepared.resumed_messages.len(), 2);
        assert_eq!(prepared.resumed_messages[0].role, MessageRole::User);
        assert_eq!(
            prepared.resumed_messages[0].content,
            vec![
                ContentBlock::Text {
                    text: "before".to_string()
                },
                ContentBlock::Text {
                    text: "after".to_string()
                }
            ]
        );
        assert_eq!(prepared.resumed_messages[1], assistant_text("visible"));
        assert_eq!(prepared.prompt_messages.len(), 3);
        assert_eq!(
            prepared.prompt_messages.last().unwrap(),
            &user_text("resume now")
        );
    }

    #[test]
    fn reconstruct_state_marks_transcript_candidates_seen_and_applies_matching_records() {
        let messages = vec![
            user_tool_result("kept"),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id("compacted"),
                    content: "<persisted-output>\npreview".to_string(),
                    is_error: false,
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id("empty"),
                    content: " \n\t ".to_string(),
                    is_error: false,
                }],
            ),
        ];
        let records = vec![
            ContentReplacementRecord::tool_result("kept", "cached preview"),
            ContentReplacementRecord::tool_result("missing", "orphan preview"),
            ContentReplacementRecord {
                kind: "future-kind".to_string(),
                tool_use_id: Some("kept".to_string()),
                replacement: Some("must not apply".to_string()),
            },
            ContentReplacementRecord {
                kind: "tool-result".to_string(),
                tool_use_id: Some("kept".to_string()),
                replacement: None,
            },
        ];

        let state = reconstruct_content_replacement_state(&messages, &records, None);

        assert_eq!(state.seen_ids, BTreeSet::from(["kept".to_string()]));
        assert_eq!(
            state.replacements,
            BTreeMap::from([("kept".to_string(), "cached preview".to_string())])
        );
    }

    #[test]
    fn reconstruct_for_subagent_resume_returns_none_when_parent_state_is_absent() {
        assert_eq!(
            reconstruct_for_subagent_resume(None, &[user_tool_result("tool-1")], &[]),
            None
        );
    }

    #[test]
    fn reconstruct_for_subagent_resume_gap_fills_from_parent_replacements() {
        let parent = ContentReplacementState {
            seen_ids: BTreeSet::new(),
            replacements: BTreeMap::from([
                ("sidechain".to_string(), "sidechain record wins".to_string()),
                ("inherited".to_string(), "parent preview".to_string()),
                ("not-in-transcript".to_string(), "ignored".to_string()),
            ]),
        };
        let messages = vec![user_tool_result("sidechain"), user_tool_result("inherited")];
        let records = vec![ContentReplacementRecord::tool_result(
            "sidechain",
            "sidechain preview",
        )];

        let state = reconstruct_for_subagent_resume(Some(&parent), &messages, &records).unwrap();

        assert_eq!(
            state.seen_ids,
            BTreeSet::from(["inherited".to_string(), "sidechain".to_string()])
        );
        assert_eq!(
            state.replacements,
            BTreeMap::from([
                ("inherited".to_string(), "parent preview".to_string()),
                ("sidechain".to_string(), "sidechain preview".to_string()),
            ])
        );
    }

    #[test]
    fn reconstruct_state_uses_structured_text_and_tool_reference_but_skips_images() {
        let messages = vec![
            user_tool_result_blocks(
                "text-block",
                vec![ToolResultContentBlock::Text {
                    text: "visible".to_string(),
                }],
            ),
            user_tool_result_blocks(
                "reference-block",
                vec![ToolResultContentBlock::ToolReference {
                    tool_name: "Search".to_string(),
                }],
            ),
            user_tool_result_blocks(
                "image-block",
                vec![ToolResultContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "base64".to_string(),
                }],
            ),
        ];

        let state = reconstruct_content_replacement_state(&messages, &[], None);

        assert_eq!(
            state.seen_ids,
            BTreeSet::from(["reference-block".to_string(), "text-block".to_string()])
        );
        assert!(state.replacements.is_empty());
    }
}
