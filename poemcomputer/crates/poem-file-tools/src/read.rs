//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：read.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::FileToolError;
use crate::internal_permission::{FileToolInternalPathContext, guard_read_path};
use poem_i18n::{t, t_with_params};
use poem_permission::PathGuard;
use std::path::PathBuf;

/// 文件读取请求。
///
/// 请求包含目标路径、可选偏移行号、可选最大行数和可选最大字节数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReadRequest {
    /// 目标路径。
    pub path: PathBuf,
    /// 起始行号（一基，从 1 开始）。
    pub offset: Option<usize>,
    /// 最大读取行数。
    pub limit: Option<usize>,
    /// 最大读取字节数。
    pub max_bytes: Option<usize>,
}

impl FileReadRequest {
    /// 创建简单读取请求（全文件）。
    pub fn simple(path: PathBuf) -> Self {
        Self {
            path,
            offset: None,
            limit: None,
            max_bytes: None,
        }
    }

    /// 创建分页读取请求。
    pub fn paginated(path: PathBuf, offset: usize, limit: usize) -> Self {
        Self {
            path,
            offset: Some(offset),
            limit: Some(limit),
            max_bytes: None,
        }
    }
}

/// 文件读取结果。
///
/// 结果包含规范化路径、文本内容、行号信息和截断标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReadResult {
    /// 规范化路径。
    pub normalized_path: PathBuf,
    /// 文件文本（带行号的 cat -n 格式）。
    pub content: String,
    /// 原始文件文本（不含行号）。
    pub raw_content: String,
    /// 内容是否被截断。
    pub truncated: bool,
    /// 本次实际返回的行数。
    pub line_count: usize,
    /// 文件总行数。
    pub total_lines: usize,
    /// 返回的起始行号（一基）。
    pub start_line: usize,
    /// 返回的结束行号（一基）。
    pub end_line: usize,
}

/// 文件读取工具。
///
/// 工具使用路径守卫限制读取范围，并按 UTF-8 文本返回内容。
/// 支持行号偏移、行数限制和字节数限制。
#[derive(Debug, Clone)]
pub struct FileReadTool {
    /// 路径守卫。
    guard: PathGuard,
    /// 显式注入的 TS internal readable path carve-out 上下文。
    internal_path_context: Option<FileToolInternalPathContext>,
}

impl FileReadTool {
    /// 创建文件读取工具。
    ///
    /// `guard` 是路径守卫；返回值不读取文件。
    pub fn new(guard: PathGuard) -> Self {
        Self {
            guard,
            internal_path_context: None,
        }
    }

    /// 配置 internal readable path carve-out 上下文。
    ///
    /// 未配置时保持原 PathGuard-only 行为；配置后仅当普通 guard 拒绝且
    /// `check_readable_internal_path` 明确允许时，才按 TS 内部路径规则继续读取。
    pub fn with_internal_path_context(mut self, context: FileToolInternalPathContext) -> Self {
        self.internal_path_context = Some(context);
        self
    }

    /// 执行读取。
    ///
    /// `request` 是读取请求；返回值包含带行号的 cat -n 格式内容。
    /// 支持行号偏移（offset）和行数限制（limit）用于大文件分页。
    /// 未指定 limit 时读取完整文本；协议层负责文件大小和 token 预算边界。
    pub fn read(&self, request: FileReadRequest) -> Result<FileReadResult, FileToolError> {
        let guarded = guard_read_path(
            &self.guard,
            self.internal_path_context.as_ref(),
            &request.path,
        )?;
        let bytes = guarded.read_bytes().map_err(|error| FileToolError::Io {
            context: t("fileTools.readFileFailed"),
            source: error,
        })?;

        // 二进制文件检测：检查前 8KB 是否包含 null 字节
        if is_binary_content(&bytes) {
            return Err(FileToolError::Io {
                context: t("fileTools.binaryFileRejected"),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    t("fileTools.binaryContent"),
                ),
            });
        }

        // TS readFileInRange 的默认语义是按总文件大小报错，而不是截断输出。
        if let Some(max) = request.max_bytes
            && bytes.len() > max
        {
            return Err(FileToolError::Io {
                context: t_with_params(
                    "fileTools.maxBytesExceeded",
                    &[
                        ("size", &bytes.len().to_string()),
                        ("max", &max.to_string()),
                    ],
                ),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    t("fileTools.fileTooLarge"),
                ),
            });
        }
        let full_content = String::from_utf8(bytes).map_err(|_| FileToolError::InvalidUtf8)?;
        let normalized_content = strip_utf8_bom(&full_content);

        // 按 TS readFileInRange 的规则拆行：剥 BOM、把 CRLF 规整为 LF，并保留尾随空行。
        let lines = split_read_lines(normalized_content);
        let total_lines = lines.len();

        // 行号偏移和限制。TS Read 在未传 limit 时读取完整范围，不按固定行数截断。
        let start_line = request.offset.unwrap_or(1).max(1);
        let offset_index = start_line.saturating_sub(1);
        let line_iter = lines.iter().skip(offset_index);
        let selected_lines: Vec<&str> = match request.limit {
            Some(limit) => line_iter.take(limit).map(String::as_str).collect(),
            None => line_iter.map(String::as_str).collect(),
        };
        let end_line = offset_index + selected_lines.len();
        let truncated_lines = request
            .limit
            .is_some_and(|limit| offset_index + limit < total_lines);

        // 生成 cat -n 格式的带行号输出
        let line_count = selected_lines.len();
        let raw_content = selected_lines.join("\n");
        let content = format_with_line_numbers(&selected_lines, start_line);

        Ok(FileReadResult {
            normalized_path: guarded.normalized,
            content,
            raw_content,
            truncated: truncated_lines,
            line_count,
            total_lines,
            start_line,
            end_line,
        })
    }

    /// 暴露路径守卫。
    ///
    /// 返回值用于测试和工具组合，不允许修改内部状态。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }
}

/// 检测文件内容是否为二进制。
///
/// 检查前 8KB 是否包含 null 字节，或不可打印且非空白字符比例是否超过 TS 阈值。
fn is_binary_content(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    if check_len == 0 {
        return false;
    }
    let mut non_printable = 0_usize;
    for byte in &bytes[..check_len] {
        if *byte == 0 {
            return true;
        }
        if *byte < 32 && *byte != b'\t' && *byte != b'\n' && *byte != b'\r' {
            non_printable += 1;
        }
    }
    non_printable as f64 / check_len as f64 > 0.1
}

/// 剥离 UTF-8 BOM。
///
/// `content` 是已按 UTF-8 解码的文本；返回值只在首字符是 BOM 时跳过该字符。
fn strip_utf8_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

/// 按 TS readFileInRange 的 fast/streaming 路径拆分行。
///
/// `content` 是已剥离 BOM 的文本；返回值会把 CRLF/CR 行尾中的 CR 去掉，并保留尾随换行产生的最后空行。
fn split_read_lines(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in content.bytes().enumerate() {
        if byte == b'\n' {
            let mut line = &content[start..index];
            if let Some(stripped) = line.strip_suffix('\r') {
                line = stripped;
            }
            lines.push(line.to_string());
            start = index + 1;
        }
    }
    let mut line = &content[start..];
    if let Some(stripped) = line.strip_suffix('\r') {
        line = stripped;
    }
    lines.push(line.to_string());
    lines
}

/// 生成 cat -n 格式的带行号输出。
///
/// `lines` 是文本行；`start_line` 是起始行号（一基）。
/// 输出格式：`行号\t文本行`，行号右对齐。
fn format_with_line_numbers(lines: &[&str], start_line: usize) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let max_line_num = start_line + lines.len() - 1;
    let width = max_line_num.to_string().len();
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| format!("{:>width$}\t{}", start_line + i, line))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileToolInternalPathContext;
    use poem_permission::EditableInternalPathContext;
    use poem_permission::ReadableInternalPathContext;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 创建测试根目录。
    fn test_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-read-test-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// 校验读取单行文件。
    #[test]
    fn read_single_line() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("single.txt");
        fs::write(&path, "hello").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.raw_content, "hello");
        assert!(result.content.contains("hello"));
        assert_eq!(result.line_count, 1);
        assert_eq!(result.total_lines, 1);
    }

    /// 校验默认无 internal context 时仍按原 PathGuard 拒绝工作区外读取。
    #[test]
    fn read_internal_path_without_context_still_requires_guard_root() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let path = internal.join("tool-results").join("out.txt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "internal").unwrap();

        let result = FileReadTool::new(guard).read(FileReadRequest::simple(path));

        assert!(matches!(
            result,
            Err(FileToolError::Permission(
                poem_permission::PermissionError::OutsideAllowedRoots { .. }
            ))
        ));
    }

    /// 校验有 readable internal context 时，对齐 TS 允许读取 tool-results 内部路径。
    #[test]
    fn read_internal_tool_results_path_with_context_bypasses_workspace_guard_like_ts() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let tool_results_dir = internal.join("tool-results");
        let path = tool_results_dir.join("out.txt");
        fs::create_dir_all(&tool_results_dir).unwrap();
        fs::write(&path, "internal result").unwrap();
        let context = FileToolInternalPathContext::readable(ReadableInternalPathContext {
            tool_results_dir: Some(tool_results_dir.display().to_string()),
            ..ReadableInternalPathContext::default()
        });

        let result = FileReadTool::new(guard)
            .with_internal_path_context(context)
            .read(FileReadRequest::simple(path.clone()))
            .unwrap();

        assert_eq!(result.normalized_path, path);
        assert_eq!(result.raw_content, "internal result");
    }

    /// 校验 readable internal context 使用目录边界判断，不允许 tool-results-evil 前缀绕过。
    #[test]
    fn read_internal_path_context_rejects_prefix_sibling_bypass() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let tool_results_dir = internal.join("tool-results");
        let sibling = internal.join("tool-results-evil").join("out.txt");
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(&sibling, "evil").unwrap();
        let context = FileToolInternalPathContext::readable(ReadableInternalPathContext {
            tool_results_dir: Some(tool_results_dir.display().to_string()),
            ..ReadableInternalPathContext::default()
        });

        let result = FileReadTool::new(guard)
            .with_internal_path_context(context)
            .read(FileReadRequest::simple(sibling));

        assert!(matches!(
            result,
            Err(FileToolError::Permission(
                poem_permission::PermissionError::OutsideAllowedRoots { .. }
            ))
        ));
    }

    /// 校验 editable-only internal context 不会被读取工具误用为 read carve-out。
    #[test]
    fn read_internal_path_with_editable_only_context_still_requires_readable_context() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let scratchpad_dir = internal.join("scratchpad");
        let path = scratchpad_dir.join("note.md");
        fs::create_dir_all(&scratchpad_dir).unwrap();
        fs::write(&path, "internal").unwrap();
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            scratchpad_dir: Some(scratchpad_dir.display().to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileReadTool::new(guard)
            .with_internal_path_context(context)
            .read(FileReadRequest::simple(path));

        assert!(matches!(
            result,
            Err(FileToolError::Permission(
                poem_permission::PermissionError::OutsideAllowedRoots { .. }
            ))
        ));
    }

    /// 校验空文件对齐 TS readFileInRange：final fragment 计作一行空行。
    #[test]
    fn read_empty_file_counts_final_fragment_as_one_line() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("empty.txt");
        fs::write(&path, "").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.raw_content, "");
        assert_eq!(result.content, "1\t");
        assert_eq!(result.line_count, 1);
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.start_line, 1);
        assert_eq!(result.end_line, 1);
    }

    /// 校验多行文件带行号输出。
    #[test]
    fn read_multi_line_with_line_numbers() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("multi.txt");
        fs::write(&path, "line1\nline2\nline3").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.total_lines, 3);
        assert_eq!(result.start_line, 1);
        assert_eq!(result.end_line, 3);
        // cat -n 格式
        assert!(result.content.contains("1\tline1"));
        assert!(result.content.contains("2\tline2"));
        assert!(result.content.contains("3\tline3"));
    }

    /// 校验读取逻辑按 TS readFileInRange 剥离 UTF-8 BOM。
    #[test]
    fn read_strips_utf8_bom() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("bom.txt");
        fs::write(&path, "\u{feff}first\nsecond").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.raw_content, "first\nsecond");
        assert_eq!(result.total_lines, 2);
        assert_eq!(result.line_count, 2);
        assert!(result.content.contains("1\tfirst"));
    }

    /// 校验读取逻辑按 TS readFileInRange 将 CRLF 规整为 LF。
    #[test]
    fn read_normalizes_crlf_to_lf() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("crlf.txt");
        fs::write(&path, "a\r\nb\r\nc").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.raw_content, "a\nb\nc");
        assert_eq!(result.total_lines, 3);
    }

    /// 校验读取逻辑按 TS readFileInRange 保留尾随换行产生的最后空行。
    #[test]
    fn read_preserves_trailing_newline_as_empty_line() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("trailing.txt");
        fs::write(&path, "a\n").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();
        assert_eq!(result.raw_content, "a\n");
        assert_eq!(result.line_count, 2);
        assert_eq!(result.total_lines, 2);
        assert_eq!(result.end_line, 2);
        assert_eq!(result.content, "1\ta\n2\t");
    }

    /// 校验分页读取。
    #[test]
    fn read_paginated() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("pages.txt");
        fs::write(&path, "a\nb\nc\nd\ne").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::paginated(path, 2, 2))
            .unwrap();
        assert_eq!(result.start_line, 2);
        assert_eq!(result.line_count, 2);
        // 行 2 和行 3，end_line = offset_index + selected_lines.len() = 1 + 2 = 3
        assert_eq!(result.end_line, 3);
        assert!(result.content.contains("2\tb"));
        assert!(result.content.contains("3\tc"));
        assert!(!result.content.contains("1\ta"));
    }

    /// 校验未指定 limit 时不会按旧的 2000 行默认值静默截断。
    #[test]
    fn read_without_limit_returns_all_lines() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("large.txt");
        let content = (1..=2005)
            .map(|line| format!("line-{line}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, content).unwrap();

        let result = FileReadTool::new(guard)
            .read(FileReadRequest::simple(path))
            .unwrap();

        assert_eq!(result.total_lines, 2005);
        assert_eq!(result.start_line, 1);
        assert_eq!(result.end_line, 2005);
        assert!(!result.truncated);
        assert!(result.raw_content.contains("line-2005"));
    }

    /// 校验二进制文件被拒绝。
    #[test]
    fn read_binary_file_rejected() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("binary.bin");
        fs::write(&path, b"hello\x00world").unwrap();
        let result = FileReadTool::new(guard).read(FileReadRequest::simple(path));
        assert!(result.is_err());
    }

    /// 校验显式 limit 仍会按分页边界截断。
    #[test]
    fn read_explicit_limit_truncates() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("large.txt");
        let content: String = (1..=3000).map(|i| format!("line{i}\n")).collect();
        fs::write(&path, &content).unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::paginated(path, 1, 2000))
            .unwrap();
        assert!(result.truncated);
        assert_eq!(result.total_lines, 3001);
        assert_eq!(result.end_line, 2000);
    }

    /// 校验 offset 超出 EOF 时返回 0 行，不把空内容误判为一个空行。
    #[test]
    fn read_offset_beyond_eof_returns_zero_lines() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("short.txt");
        fs::write(&path, "only").unwrap();
        let result = FileReadTool::new(guard)
            .read(FileReadRequest::paginated(path, 3, 2))
            .unwrap();
        assert_eq!(result.raw_content, "");
        assert_eq!(result.content, "");
        assert_eq!(result.line_count, 0);
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.start_line, 3);
        assert_eq!(result.end_line, 2);
    }

    /// 校验 max_bytes 对齐 TS readFileInRange：按总文件大小报错而不是截断。
    #[test]
    fn read_max_bytes_rejects_total_file_size() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("too-large.txt");
        fs::write(&path, "0123456789").unwrap();
        let result = FileReadTool::new(guard).read(FileReadRequest {
            path,
            offset: None,
            limit: None,
            max_bytes: Some(5),
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("超过最大允许大小"));
        assert!(error.contains("offset 和 limit"));
    }

    /// 校验 is_binary_content 函数。
    #[test]
    fn binary_detection() {
        assert!(is_binary_content(b"hello\x00world"));
        assert!(is_binary_content(&[1, 2, 3, b'a', b'b', b'c']));
        assert!(!is_binary_content(b"hello world"));
        assert!(!is_binary_content(b""));
    }

    /// 校验 format_with_line_numbers 函数。
    #[test]
    fn line_number_format() {
        let lines = vec!["a", "b", "c"];
        let formatted = format_with_line_numbers(&lines, 1);
        assert_eq!(formatted, "1\ta\n2\tb\n3\tc");
    }
}
