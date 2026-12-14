//! 自动记忆召回/提取上下文连接。
//!
//! 本模块将 `poem-memory` 中的 memdir 清单扫描器连接到一个服务级合约，
//! 使运行时代码可以将其传入召回和提取提示中。

use poem_i18n::t_with_params;
use poem_memory::{MemdirScanner, MemoryError, MemoryHeader, format_memory_manifest};
use poem_permission::PathGuard;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// memdir 清单扫描的默认超时上限。
pub const DEFAULT_MEMORY_RECALL_TIMEOUT: Duration = Duration::from_secs(5);

/// 查询时记忆选择器使用的系统提示。
///
/// 对标 TS `memdir/findRelevantMemories.ts`。
pub const SELECT_MEMORIES_SYSTEM_PROMPT: &str = "You are selecting memories that will be useful to Poem Code as it processes a user's query. You will be given the user's query and a list of available memory files with their filenames and descriptions.\n\nReturn a list of filenames for the memories that will clearly be useful to Poem Code as it processes the user's query (up to 5). Only include memories that you are certain will be helpful based on their name and description.\n- If you are unsure if a memory will be useful in processing the user's query, then do not include it in your list. Be selective and discerning.\n- If there are no memories in the list that would clearly be useful, feel free to return an empty list.\n- If a list of recently-used tools is provided, do not select memories that are usage reference or API documentation for those tools (Poem Code is already exercising them). DO still select memories containing warnings, gotchas, or known issues about those tools \u{2014} active use is exactly when those matter.\n";

/// 自动记忆召回上下文准备的服务级错误。
///
/// 错误码占用 poem-services memory_recall 子范围 0xP0014021–0xP0014022；
/// `error_code()` 返回稳定字符串（底层 `PermissionError`/`MemoryError`
/// 各自还带有自身的错误码）。
#[derive(Debug)]
pub enum MemoryRecallError {
    /// 为请求的根路径构建路径守卫失败。
    Permission(poem_permission::PermissionError),
    /// 底层内存扫描器失败。
    Memory(MemoryError),
}

impl From<poem_permission::PermissionError> for MemoryRecallError {
    fn from(e: poem_permission::PermissionError) -> Self {
        Self::Permission(e)
    }
}

impl From<MemoryError> for MemoryRecallError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

impl fmt::Display for MemoryRecallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission(e) => write!(
                f,
                "[0xP0014021] {}",
                t_with_params(
                    "services.memoryRecallPermissionFailed",
                    &[("error", &e.to_string())]
                )
            ),
            Self::Memory(e) => write!(
                f,
                "[0xP0014022] {}",
                t_with_params(
                    "services.memoryRecallManifestFailed",
                    &[("error", &e.to_string())]
                )
            ),
        }
    }
}

impl std::error::Error for MemoryRecallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Permission(e) => Some(e),
            Self::Memory(e) => Some(e),
        }
    }
}

impl MemoryRecallError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Permission(_) => "0xP0014021",
            Self::Memory(_) => "0xP0014022",
        }
    }
}

/// 运行时合约使用的可序列化头部结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallMemoryHeader {
    /// 相对于自动记忆目录的路径。
    pub filename: String,
    /// 绝对路径或受守卫保护的文件系统路径。
    pub file_path: PathBuf,
    /// 自 Unix 纪元以来的最后修改时间（毫秒）。
    pub mtime_ms: u64,
    /// 可选的 frontmatter 描述。
    pub description: Option<String>,
    /// 可选的 frontmatter 类型，为稳定的 TS 兼容字符串。
    pub memory_type: Option<String>,
}

impl From<MemoryHeader> for RecallMemoryHeader {
    fn from(value: MemoryHeader) -> Self {
        Self {
            filename: value.filename,
            file_path: value.file_path,
            mtime_ms: value.mtime_ms,
            description: value.description,
            memory_type: value
                .memory_type
                .map(|memory_type| memory_type.as_str().to_string()),
        }
    }
}

/// 传递给记忆召回和提取提示构建器的上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallMemoryContext {
    /// 已扫描的自动记忆目录。
    pub memory_dir: PathBuf,
    /// 按最新优先排列的记忆头部，由扫描器限制数量。
    pub memories: Vec<RecallMemoryHeader>,
    /// 提示合约使用的格式化清单文本。
    pub manifest: String,
}

/// 为模型/运行时提供者准备的查询时记忆选择器请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySelectionRequest {
    /// 模型提供者的提示合约。
    pub system_prompt: String,
    /// 包含查询、可用记忆清单和工具部分的用户负载。
    pub user_prompt: String,
    /// 经过去重过滤后有资格被选择的记忆。
    pub candidate_memories: Vec<RecallMemoryHeader>,
    /// 包含在 `user_prompt` 中的格式化候选清单。
    pub manifest: String,
    /// 包含的最近使用工具，用于抑制嘈杂的参考类记忆。
    pub recent_tools: Vec<String>,
}

/// 运行时结果结构，等价于 TS `RelevantMemory`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelevantMemory {
    /// 要读取/注入的绝对路径或受守卫保护的文件系统路径。
    pub path: PathBuf,
    /// 自 Unix 纪元以来的最后修改时间（毫秒）。
    pub mtime_ms: u64,
}

impl RecallMemoryContext {
    /// 当没有可供召回/提取的自动记忆文件时返回 true。
    pub fn is_empty(&self) -> bool {
        self.memories.is_empty()
    }

    /// 将清单渲染为召回提示载荷。
    pub fn recall_prompt_context(&self) -> Option<&str> {
        if self.manifest.is_empty() {
            None
        } else {
            Some(&self.manifest)
        }
    }

    /// 将清单渲染为提取提示的输入部分。
    pub fn extraction_prompt_context(&self) -> Option<String> {
        self.recall_prompt_context()
            .map(|manifest| format!("Existing auto-memory manifest:\n{manifest}"))
    }

    /// 构建查询时选择器请求，在召回完整记忆文件之前使用。
    ///
    /// 对标 TS `findRelevantMemories`：过滤已在前几轮展示过的记忆，
    /// 当没有候选记忆时跳过选择器，格式化清单，并仅在非空时追加
    /// 最近使用工具部分。模型调用本身有意留给运行时提供者处理。
    pub fn selection_request(
        &self,
        query: &str,
        recent_tools: &[String],
        already_surfaced: &HashSet<PathBuf>,
    ) -> Option<MemorySelectionRequest> {
        let candidate_memories = self
            .memories
            .iter()
            .filter(|memory| !already_surfaced.contains(&memory.file_path))
            .cloned()
            .collect::<Vec<_>>();

        if candidate_memories.is_empty() {
            return None;
        }

        let manifest = format_recall_memory_manifest(&candidate_memories);
        let tools_section = if recent_tools.is_empty() {
            String::new()
        } else {
            format!("\n\nRecently used tools: {}", recent_tools.join(", "))
        };

        Some(MemorySelectionRequest {
            system_prompt: SELECT_MEMORIES_SYSTEM_PROMPT.to_string(),
            user_prompt: format!(
                "Query: {query}\n\nAvailable memories:\n{manifest}{tools_section}"
            ),
            candidate_memories,
            manifest,
            recent_tools: recent_tools.to_vec(),
        })
    }

    /// 将模型选择的文件名解析为对应的记忆路径，丢弃无效名称。
    ///
    /// TS 仅接受候选清单中存在的文件名，静默忽略幻觉产生的或过时的文件名。
    pub fn resolve_selected_memories(
        &self,
        selected_filenames: &[String],
        candidate_memories: &[RecallMemoryHeader],
    ) -> Vec<RelevantMemory> {
        selected_filenames
            .iter()
            .filter_map(|filename| {
                candidate_memories
                    .iter()
                    .find(|memory| memory.filename == *filename)
                    .map(|memory| RelevantMemory {
                        path: memory.file_path.clone(),
                        mtime_ms: memory.mtime_ms,
                    })
            })
            .collect()
    }
}

fn format_recall_memory_manifest(memories: &[RecallMemoryHeader]) -> String {
    let headers = memories
        .iter()
        .map(|memory| MemoryHeader {
            filename: memory.filename.clone(),
            file_path: memory.file_path.clone(),
            mtime_ms: memory.mtime_ms,
            description: memory.description.clone(),
            memory_type: memory
                .memory_type
                .as_deref()
                .and_then(poem_memory::MemoryType::parse),
        })
        .collect::<Vec<_>>();
    format_memory_manifest(&headers)
}

/// 为召回/提取准备自动记忆上下文的服务。
#[derive(Debug, Clone)]
pub struct MemoryRecallService {
    scanner: MemdirScanner,
    timeout: Duration,
}

impl MemoryRecallService {
    /// 从已批准的文件系统根路径创建召回服务。
    pub fn new(
        allowed_roots: impl IntoIterator<Item = PathBuf>,
    ) -> Result<Self, MemoryRecallError> {
        Self::with_timeout(allowed_roots, DEFAULT_MEMORY_RECALL_TIMEOUT)
    }

    /// 使用显式扫描超时创建召回服务。
    pub fn with_timeout(
        allowed_roots: impl IntoIterator<Item = PathBuf>,
        timeout: Duration,
    ) -> Result<Self, MemoryRecallError> {
        let guard = PathGuard::new(allowed_roots)?;
        Ok(Self {
            scanner: MemdirScanner::new(guard),
            timeout,
        })
    }

    /// 扫描自动记忆目录并返回运行时召回合约。
    pub fn build_context(
        &self,
        memory_dir: impl AsRef<Path>,
        cancelled: bool,
    ) -> Result<RecallMemoryContext, MemoryRecallError> {
        let memory_dir = memory_dir.as_ref().to_path_buf();
        let headers = self
            .scanner
            .scan_headers(&memory_dir, cancelled, self.timeout)?;
        let manifest = format_memory_manifest(&headers);
        Ok(RecallMemoryContext {
            memory_dir,
            memories: headers.into_iter().map(RecallMemoryHeader::from).collect(),
            manifest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::thread;
    use tempfile::tempdir;

    #[test]
    fn builds_recall_context_from_memdir_manifest_scan() {
        let temp = tempdir().unwrap();
        let memory_dir = temp.path().join("auto-memory");
        fs::create_dir_all(memory_dir.join("nested")).unwrap();
        fs::write(
            memory_dir.join("older.md"),
            "---\ndescription: Prefer concise final answers\ntype: user\n---\nbody\n",
        )
        .unwrap();
        thread::sleep(Duration::from_millis(25));
        fs::write(
            memory_dir.join("nested").join("newer.md"),
            "---\ndescription: Runtime uses poem-services\ntype: project\n---\nbody\n",
        )
        .unwrap();
        fs::write(memory_dir.join("MEMORY.md"), "legacy index").unwrap();

        let service = MemoryRecallService::new([temp.path().to_path_buf()]).unwrap();
        let context = service.build_context(&memory_dir, false).unwrap();

        assert_eq!(context.memories.len(), 2);
        assert_eq!(context.memories[0].filename, "nested/newer.md");
        assert_eq!(context.memories[0].memory_type.as_deref(), Some("project"));
        assert!(context.manifest.contains("[project] nested/newer.md"));
        assert!(context.manifest.contains("Runtime uses poem-services"));
        assert!(!context.manifest.contains("MEMORY.md"));
        assert_eq!(
            context.recall_prompt_context(),
            Some(context.manifest.as_str())
        );
    }

    #[test]
    fn exposes_manifest_for_extraction_prompt_contract() {
        let context = RecallMemoryContext {
            memory_dir: PathBuf::from("/repo/.poem/auto-memory"),
            memories: vec![RecallMemoryHeader {
                filename: "prefs.md".to_string(),
                file_path: PathBuf::from("/repo/.poem/auto-memory/prefs.md"),
                mtime_ms: 1,
                description: Some("Prefer Rust".to_string()),
                memory_type: Some("user".to_string()),
            }],
            manifest: "- [user] prefs.md (1970-01-01T00:00:00.001Z): Prefer Rust".to_string(),
        };

        assert_eq!(
            context.extraction_prompt_context().as_deref(),
            Some(
                "Existing auto-memory manifest:\n- [user] prefs.md (1970-01-01T00:00:00.001Z): Prefer Rust"
            )
        );
    }

    #[test]
    fn builds_query_time_selection_request_like_ts_find_relevant_memories() {
        let context = RecallMemoryContext {
            memory_dir: PathBuf::from("/repo/.poem/auto-memory"),
            memories: vec![
                RecallMemoryHeader {
                    filename: "prefs.md".to_string(),
                    file_path: PathBuf::from("/repo/.poem/auto-memory/prefs.md"),
                    mtime_ms: 1,
                    description: Some("Prefer concise answers".to_string()),
                    memory_type: Some("user".to_string()),
                },
                RecallMemoryHeader {
                    filename: "tools/spawn.md".to_string(),
                    file_path: PathBuf::from("/repo/.poem/auto-memory/tools/spawn.md"),
                    mtime_ms: 2,
                    description: Some("Known issue when using spawn tool".to_string()),
                    memory_type: Some("reference".to_string()),
                },
            ],
            manifest: String::new(),
        };
        let request = context
            .selection_request(
                "What should I remember before using spawn?",
                &["mcp__x__spawn".to_string(), "Read".to_string()],
                &HashSet::new(),
            )
            .unwrap();

        assert_eq!(request.system_prompt, SELECT_MEMORIES_SYSTEM_PROMPT);
        assert!(request.user_prompt.starts_with(
            "Query: What should I remember before using spawn?\n\nAvailable memories:\n"
        ));
        assert!(
            request
                .user_prompt
                .contains("- [user] prefs.md (1970-01-01T00:00:00.001Z): Prefer concise answers")
        );
        assert!(request.user_prompt.contains(
            "- [reference] tools/spawn.md (1970-01-01T00:00:00.002Z): Known issue when using spawn tool"
        ));
        assert!(
            request
                .user_prompt
                .contains("\n\nRecently used tools: mcp__x__spawn, Read")
        );
        assert_eq!(request.candidate_memories.len(), 2);
    }

    #[test]
    fn selection_request_filters_already_surfaced_before_prompting() {
        let surfaced_path = PathBuf::from("/repo/.poem/auto-memory/prefs.md");
        let context = RecallMemoryContext {
            memory_dir: PathBuf::from("/repo/.poem/auto-memory"),
            memories: vec![
                RecallMemoryHeader {
                    filename: "prefs.md".to_string(),
                    file_path: surfaced_path.clone(),
                    mtime_ms: 1,
                    description: Some("Already shown".to_string()),
                    memory_type: Some("user".to_string()),
                },
                RecallMemoryHeader {
                    filename: "project.md".to_string(),
                    file_path: PathBuf::from("/repo/.poem/auto-memory/project.md"),
                    mtime_ms: 2,
                    description: Some("Fresh project context".to_string()),
                    memory_type: Some("project".to_string()),
                },
            ],
            manifest: String::new(),
        };
        let already_surfaced = HashSet::from([surfaced_path]);
        let request = context
            .selection_request("Use project context", &[], &already_surfaced)
            .unwrap();

        assert_eq!(request.candidate_memories.len(), 1);
        assert_eq!(request.candidate_memories[0].filename, "project.md");
        assert!(!request.user_prompt.contains("prefs.md"));
        assert!(!request.user_prompt.contains("Recently used tools:"));
    }

    #[test]
    fn selection_request_skips_provider_when_no_candidates_remain() {
        let surfaced_path = PathBuf::from("/repo/.poem/auto-memory/prefs.md");
        let context = RecallMemoryContext {
            memory_dir: PathBuf::from("/repo/.poem/auto-memory"),
            memories: vec![RecallMemoryHeader {
                filename: "prefs.md".to_string(),
                file_path: surfaced_path.clone(),
                mtime_ms: 1,
                description: Some("Already shown".to_string()),
                memory_type: Some("user".to_string()),
            }],
            manifest: String::new(),
        };

        assert!(
            context
                .selection_request("Any relevant memory?", &[], &HashSet::from([surfaced_path]))
                .is_none()
        );
    }

    #[test]
    fn resolves_selected_memories_drops_invalid_model_filenames_like_ts() {
        let context = RecallMemoryContext {
            memory_dir: PathBuf::from("/repo/.poem/auto-memory"),
            memories: Vec::new(),
            manifest: String::new(),
        };
        let candidates = vec![
            RecallMemoryHeader {
                filename: "prefs.md".to_string(),
                file_path: PathBuf::from("/repo/.poem/auto-memory/prefs.md"),
                mtime_ms: 11,
                description: Some("Prefer Rust".to_string()),
                memory_type: Some("user".to_string()),
            },
            RecallMemoryHeader {
                filename: "project.md".to_string(),
                file_path: PathBuf::from("/repo/.poem/auto-memory/project.md"),
                mtime_ms: 22,
                description: Some("Project rollout".to_string()),
                memory_type: Some("project".to_string()),
            },
        ];
        let selected = context.resolve_selected_memories(
            &[
                "missing.md".to_string(),
                "project.md".to_string(),
                "prefs.md".to_string(),
            ],
            &candidates,
        );

        assert_eq!(
            selected,
            vec![
                RelevantMemory {
                    path: PathBuf::from("/repo/.poem/auto-memory/project.md"),
                    mtime_ms: 22,
                },
                RelevantMemory {
                    path: PathBuf::from("/repo/.poem/auto-memory/prefs.md"),
                    mtime_ms: 11,
                },
            ]
        );
    }

    #[test]
    fn rejects_memory_dir_outside_allowed_roots() {
        let temp = tempdir().unwrap();
        let outside = tempdir().unwrap();
        fs::create_dir_all(outside.path()).unwrap();

        let service = MemoryRecallService::new([temp.path().to_path_buf()]).unwrap();
        let error = service.build_context(outside.path(), false).unwrap_err();

        assert!(matches!(
            error,
            MemoryRecallError::Memory(MemoryError::Permission(_))
        ));
    }
}
