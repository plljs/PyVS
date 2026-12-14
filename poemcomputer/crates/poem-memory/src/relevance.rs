//! AI 相关记忆选择。
//!
//! 本模块复刻 TS `findRelevantMemories.ts`，使用 AI 模型从记忆文件列表中
//! 选择与当前查询最相关的记忆（最多 5 条）。

use crate::MemoryError;
use crate::memdir::{MemoryHeader, format_memory_manifest};
use poem_i18n::{t, t_with_params};
use std::collections::HashSet;
use std::path::PathBuf;

/// 最大选择记忆数量。
const MAX_SELECTED_MEMORIES: usize = 5;

/// AI 选择记忆的系统提示。
///
/// 对齐 TS `SELECT_MEMORIES_SYSTEM_PROMPT`。
const SELECT_MEMORIES_SYSTEM_PROMPT: &str = "\
You are selecting memories that will be useful to Poem Code as it processes a user's query. \
You will be given the user's query and a list of available memory files with their filenames and descriptions.

Return a list of filenames for the memories that will clearly be useful to Poem Code as it processes the user's query (up to 5). \
Only include memories that you are certain will be helpful based on their name and description.
- If you are unsure if a memory will be useful in processing the user's query, then do not include it in your list. Be selective and discerning.
- If there are no memories in the list that would clearly be useful, feel free to return an empty list.
- If a list of recently-used tools is provided, do not select memories that are usage reference or API documentation for those tools \
(Poem Code is already exercising them). DO still select memories containing warnings, gotchas, or known issues about those tools — \
active use is exactly when those matter.";

/// 相关记忆结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelevantMemory {
    /// 记忆文件绝对路径。
    pub path: PathBuf,
    /// 文件修改时间（毫秒）。
    pub mtime_ms: u64,
}

/// AI 侧查询接口。
///
/// 该 trait 抽象 AI 模型调用，使记忆选择不直接依赖具体的 HTTP 客户端。
/// 生产实现应调用真实模型 API；测试实现可返回固定结果。
pub trait SideQueryProvider: Send + Sync {
    /// 执行侧查询。
    ///
    /// `system` 是系统提示；`user` 是用户消息；返回模型文本响应。
    fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError>;
    /// Bind a trusted native operation without inferring it from memory/user text.
    /// Custom providers retain their existing behavior unless they support routing.
    fn query_for_operation(
        &self,
        _operation: &str,
        system: &str,
        user: &str,
    ) -> Result<String, SideQueryError> {
        self.query(system, user)
    }
    /// Providers may combine independent prompts into one model request.
    fn query_batch(&self, system: &str, users: &[String]) -> Result<Vec<String>, SideQueryError> {
        users.iter().map(|user| self.query(system, user)).collect()
    }
}

/// 侧查询错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideQueryError {
    /// 请求失败。
    RequestFailed { reason: String },
    /// 响应解析失败。
    ParseFailed { reason: String },
    /// 查询被取消。
    Cancelled,
}

impl std::fmt::Display for SideQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            SideQueryError::RequestFailed { reason } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params("memory.sideQueryRequestFailed", &[("reason", reason)])
                )
            }
            SideQueryError::ParseFailed { reason } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params("memory.sideQueryParseFailed", &[("reason", reason)])
                )
            }
            SideQueryError::Cancelled => write!(f, "[{code}] {}", t("memory.sideQueryCancelled")),
        }
    }
}

impl SideQueryError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-memory relevance 子范围 0xP000B101–0xP000B103。
    pub fn error_code(&self) -> &'static str {
        match self {
            SideQueryError::RequestFailed { .. } => "0xP000B101",
            SideQueryError::ParseFailed { .. } => "0xP000B102",
            SideQueryError::Cancelled => "0xP000B103",
        }
    }
}

impl std::error::Error for SideQueryError {}

/// 从记忆文件列表中查找与查询相关的记忆。
///
/// 对齐 TS `findRelevantMemories()`：
/// 1. 扫描记忆目录获取 header 列表
/// 2. 排除已显示的记忆
/// 3. 使用 AI 模型选择最相关的记忆（最多 5 条）
/// 4. 返回选中的记忆路径和修改时间
///
/// `query` 是用户查询文本；
/// `memories` 是扫描得到的记忆 header 列表；
/// `recent_tools` 是最近使用的工具名称列表（用于排除工具参考文档）；
/// `already_surfaced` 是之前已显示的记忆路径集合（避免重复选择）；
/// `provider` 是 AI 侧查询提供者。
pub fn find_relevant_memories(
    query: &str,
    memories: &[MemoryHeader],
    recent_tools: &[String],
    already_surfaced: &HashSet<PathBuf>,
    provider: &dyn SideQueryProvider,
) -> Result<Vec<RelevantMemory>, MemoryError> {
    // 过滤已显示的记忆
    let candidates: Vec<&MemoryHeader> = memories
        .iter()
        .filter(|m| !already_surfaced.contains(&m.file_path))
        .collect();

    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    // 使用 AI 选择相关记忆
    let selected_filenames = select_relevant_memories(query, &candidates, recent_tools, provider)?;

    // 将选中的文件名映射回 header
    let by_filename: std::collections::HashMap<&str, &MemoryHeader> = candidates
        .iter()
        .map(|header| (header.filename.as_str(), *header))
        .collect();

    let selected = selected_filenames
        .iter()
        .filter_map(|filename| by_filename.get(filename.as_str()))
        .take(MAX_SELECTED_MEMORIES)
        .map(|header| RelevantMemory {
            path: header.file_path.clone(),
            mtime_ms: header.mtime_ms,
        })
        .collect();

    Ok(selected)
}

/// 使用 AI 模型选择相关记忆。
fn select_relevant_memories(
    query: &str,
    memories: &[&MemoryHeader],
    recent_tools: &[String],
    provider: &dyn SideQueryProvider,
) -> Result<Vec<String>, MemoryError> {
    let valid_filenames: HashSet<&str> = memories.iter().map(|m| m.filename.as_str()).collect();
    let manifest =
        format_memory_manifest(&memories.iter().map(|m| (*m).clone()).collect::<Vec<_>>());

    // 构造用户消息
    let tools_section = if recent_tools.is_empty() {
        String::new()
    } else {
        format!("\n\nRecently used tools: {}", recent_tools.join(", "))
    };

    let user_message = format!(
        "Query: {}\n\nAvailable memories:\n{}{}",
        query, manifest, tools_section
    );

    // 调用 AI 模型
    let response = provider
        .query_for_operation("memory_file_select", &format!("{SELECT_MEMORIES_SYSTEM_PROMPT}\nReturn exactly one JSON object with selected_memories: an array of supplied filenames, at most five; [] is valid. No tools, prose or invented filenames."), &user_message)
        .map_err(|error| MemoryError::Io {
            context: t_with_params(
                "memory.aiSelectQueryFailed",
                &[("error", &error.to_string())],
            ),
            source: std::io::Error::new(std::io::ErrorKind::Other, error.to_string()),
        })?;

    // 解析 JSON 响应
    parse_selected_memories(&response, &valid_filenames)
}

/// 解析 AI 模型返回的 JSON 响应。
///
/// 预期格式: `{"selected_memories": ["file1.md", "file2.md"]}`
fn parse_selected_memories(
    response: &str,
    valid_filenames: &HashSet<&str>,
) -> Result<Vec<String>, MemoryError> {
    // 尝试提取 JSON 对象
    let json_str = extract_json_object(response).ok_or_else(|| MemoryError::Io {
        context: t("memory.aiSelectNoJson"),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, "no JSON object found"),
    })?;

    // 解析 JSON
    let parsed: serde_json::Value =
        serde_json::from_str(json_str).map_err(|error| MemoryError::Io {
            context: t_with_params(
                "memory.aiSelectJsonParseFailed",
                &[("error", &error.to_string())],
            ),
            source: error.into(),
        })?;

    // 提取 selected_memories 数组
    let selected = parsed
        .get("selected_memories")
        .and_then(|value| value.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|item| item.as_str().map(String::from))
                .filter(|filename| valid_filenames.contains(filename.as_str()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Ok(selected)
}

/// 从响应文本中提取 JSON 对象。
///
/// 查找第一个 `{` 和匹配的 `}`。
fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let mut depth = 0i32;
    for (i, ch) in text[start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// 基于关键词的简单记忆选择器。
///
/// 当 AI 模型不可用时的回退方案，基于查询和记忆文件名/描述的
/// 关键词重叠度选择记忆。
pub fn select_memories_by_keyword(
    query: &str,
    memories: &[MemoryHeader],
    already_surfaced: &HashSet<PathBuf>,
    limit: usize,
) -> Vec<RelevantMemory> {
    let query_lower = query.to_lowercase();
    let query_words: HashSet<&str> = query_lower.split_whitespace().collect();

    let mut scored: Vec<(usize, &MemoryHeader)> = memories
        .iter()
        .filter(|m| !already_surfaced.contains(&m.file_path))
        .filter_map(|header| {
            let mut score = 0usize;

            // 文件名匹配
            let filename_lower = header.filename.to_lowercase();
            for word in &query_words {
                if filename_lower.contains(word) {
                    score += 10;
                }
            }

            // 描述匹配
            if let Some(desc) = &header.description {
                let desc_lower = desc.to_lowercase();
                for word in &query_words {
                    if desc_lower.contains(word) {
                        score += 5;
                    }
                }
            }

            if score > 0 {
                Some((score, header))
            } else {
                None
            }
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0));

    scored
        .into_iter()
        .take(limit)
        .map(|(_, header)| RelevantMemory {
            path: header.file_path.clone(),
            mtime_ms: header.mtime_ms,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// 测试用的固定侧查询提供者。
    struct FixedSideQueryProvider {
        response: String,
    }

    impl SideQueryProvider for FixedSideQueryProvider {
        fn query(&self, _system: &str, _user: &str) -> Result<String, SideQueryError> {
            Ok(self.response.clone())
        }
    }

    /// 返回空选择的侧查询提供者。
    struct EmptySideQueryProvider;

    impl SideQueryProvider for EmptySideQueryProvider {
        fn query(&self, _system: &str, _user: &str) -> Result<String, SideQueryError> {
            Ok(r#"{"selected_memories": []}"#.to_string())
        }
    }

    fn make_header(filename: &str, description: Option<&str>) -> MemoryHeader {
        MemoryHeader {
            filename: filename.to_string(),
            file_path: PathBuf::from(format!("/mem/{}", filename)),
            mtime_ms: 1000,
            description: description.map(String::from),
            memory_type: None,
        }
    }

    #[test]
    fn find_relevant_memories_returns_empty_when_no_candidates() {
        let provider = EmptySideQueryProvider;
        let result =
            find_relevant_memories("test query", &[], &[], &HashSet::new(), &provider).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn find_relevant_memories_excludes_already_surfaced() {
        let headers = vec![
            make_header("rust.md", Some("Rust tips")),
            make_header("python.md", Some("Python tips")),
        ];
        let mut surfaced = HashSet::new();
        surfaced.insert(PathBuf::from("/mem/rust.md"));

        let provider = FixedSideQueryProvider {
            response: r#"{"selected_memories": ["python.md"]}"#.to_string(),
        };

        let result =
            find_relevant_memories("python query", &headers, &[], &surfaced, &provider).unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, PathBuf::from("/mem/python.md"));
    }

    #[test]
    fn find_relevant_memories_selects_from_ai_response() {
        let headers = vec![
            make_header("api.md", Some("API usage guide")),
            make_header("style.md", Some("Code style rules")),
        ];

        let provider = FixedSideQueryProvider {
            response: r#"{"selected_memories": ["api.md"]}"#.to_string(),
        };

        let result = find_relevant_memories(
            "how to use the API",
            &headers,
            &[],
            &HashSet::new(),
            &provider,
        )
        .unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, PathBuf::from("/mem/api.md"));
    }

    #[test]
    fn find_relevant_memories_filters_invalid_filenames() {
        let headers = vec![make_header("real.md", Some("Real memory"))];

        let provider = FixedSideQueryProvider {
            response: r#"{"selected_memories": ["fake.md", "real.md"]}"#.to_string(),
        };

        let result =
            find_relevant_memories("query", &headers, &[], &HashSet::new(), &provider).unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, PathBuf::from("/mem/real.md"));
    }

    #[test]
    fn extract_json_object_finds_nested_braces() {
        let text = r#"Some text {"selected_memories": ["a.md"]} more"#;
        let json = extract_json_object(text).unwrap();
        assert_eq!(json, r#"{"selected_memories": ["a.md"]}"#);
    }

    #[test]
    fn extract_json_object_returns_none_for_no_json() {
        assert!(extract_json_object("no json here").is_none());
    }

    #[test]
    fn select_memories_by_keyword_matches_filename() {
        let headers = vec![
            make_header("rust-style.md", Some("Rust coding style")),
            make_header("python-style.md", Some("Python coding style")),
        ];

        let result = select_memories_by_keyword("rust", &headers, &HashSet::new(), 5);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, PathBuf::from("/mem/rust-style.md"));
    }

    #[test]
    fn select_memories_by_keyword_matches_description() {
        let headers = vec![
            make_header("tips.md", Some("Git workflow tips")),
            make_header("other.md", Some("Unrelated content")),
        ];

        let result = select_memories_by_keyword("git", &headers, &HashSet::new(), 5);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, PathBuf::from("/mem/tips.md"));
    }

    #[test]
    fn select_memories_by_keyword_respects_limit() {
        let headers = vec![
            make_header("a.md", Some("Rust tips a")),
            make_header("b.md", Some("Rust tips b")),
            make_header("c.md", Some("Rust tips c")),
        ];

        let result = select_memories_by_keyword("rust", &headers, &HashSet::new(), 2);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn select_memories_by_keyword_excludes_surfaced() {
        let headers = vec![make_header("rust.md", Some("Rust tips"))];
        let mut surfaced = HashSet::new();
        surfaced.insert(PathBuf::from("/mem/rust.md"));

        let result = select_memories_by_keyword("rust", &headers, &surfaced, 5);
        assert!(result.is_empty());
    }
}
