//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：grep.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{IgnoreRules, SearchError, SearchPattern};
use poem_i18n::{t, t_with_params};
use poem_permission::PathGuard;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Grep 默认排除的版本控制目录。
///
/// 该列表对齐 TS GrepTool 的 `VCS_DIRECTORIES_TO_EXCLUDE`。
const VCS_DIRECTORIES_TO_EXCLUDE: &[&str] = &[".git", ".svn", ".hg", ".bzr", ".jj", ".sl"];
const MAX_COLUMNS: usize = 500;
const OMITTED_LONG_LINE: &str = "[Omitted long matching line]";

/// Grep 输出模式。
///
/// 对应 TS `GrepTool` 的 `output_mode` 参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrepOutputMode {
    /// 返回匹配行内容（默认）。
    Content,
    /// 仅返回包含匹配的文件路径。
    FilesWithMatches,
    /// 仅返回每个文件的匹配计数。
    Count,
}

/// Grep 请求。
///
/// 请求包含搜索根目录、查询文本和最大结果数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepRequest {
    /// 搜索根目录。
    pub root: PathBuf,
    /// 查询文本。
    pub query: String,
    /// 是否大小写敏感。
    pub case_sensitive: bool,
    /// 是否按轻量正则解释。
    pub regex_like: bool,
    /// 是否启用多行 dotall 正则模式。
    pub multiline: bool,
    /// 最大结果数。
    pub limit: usize,
    /// 超时时间。
    pub timeout: Option<Duration>,
    /// 取消标记。
    pub cancelled: bool,
    /// 输出模式。
    pub output_mode: GrepOutputMode,
    /// 匹配行后显示的行数（-A）。
    pub after_context: usize,
    /// 匹配行前显示的行数（-B）。
    pub before_context: usize,
    /// 匹配行前后显示的行数（-C），同时设置 before 和 after。
    pub context: usize,
    /// Glob 过滤模式（如 `*.rs`）。
    pub glob: Option<String>,
    /// 文件类型过滤（如 `rust`、`ts`、`md`）。
    pub file_type: Option<String>,
    /// 跳过前 N 个结果。
    pub offset: usize,
}

/// Grep 命中。
///
/// 命中包含文件路径、行号和行文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepMatch {
    /// 文件路径。
    pub path: PathBuf,
    /// 一基行号。
    pub line_number: usize,
    /// 行文本。
    pub line: String,
    /// 上下文行（行号, 文本）。
    pub context_lines: Vec<(usize, String)>,
}

/// Grep 计数结果。
///
/// 用于 `Count` 输出模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepCountResult {
    /// 文件路径。
    pub path: PathBuf,
    /// 匹配数量。
    pub count: usize,
}

/// Grep 工具。
///
/// 工具递归读取 UTF-8 文本文件并执行字面量搜索。
#[derive(Debug, Clone)]
pub struct GrepTool {
    /// 路径守卫。
    guard: PathGuard,
    /// 忽略规则。
    ignore: IgnoreRules,
}

impl GrepTool {
    /// 创建 Grep 工具。
    ///
    /// `guard` 是路径守卫；`ignore` 是忽略规则。
    pub fn new(guard: PathGuard, ignore: IgnoreRules) -> Self {
        Self { guard, ignore }
    }

    /// 返回路径守卫的引用。
    ///
    /// 用于工具层在 `requires_permission` 中检查路径是否在允许根目录内，
    /// 避免路径校验在 execute 内部直接失败而绕过权限请求流程。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }

    /// 执行 Grep。
    ///
    /// `request` 是搜索请求；返回值按路径和行号排序。
    /// 支持输出模式（content/files_with_matches/count）、上下文行和 glob 过滤。
    pub fn search(&self, request: GrepRequest) -> Result<Vec<GrepMatch>, SearchError> {
        if request.query.is_empty() {
            return Err(SearchError::InvalidInput {
                reason: t("search.grepQueryCannotBeEmpty").to_string(),
            });
        }
        let root = self.guard.guard_resolve(&request.root)?.normalized;
        let search_root = grep_relative_root(&root);
        if request.cancelled {
            return Err(SearchError::Cancelled);
        }
        let started_at = Instant::now();
        let pattern = build_search_pattern(&request)?;
        let before_ctx = request.context.max(request.before_context);
        let after_ctx = request.context.max(request.after_context);
        let mut matches = Vec::new();
        visit_grep_files(&root, &mut |path| {
            if request
                .timeout
                .is_some_and(|timeout| started_at.elapsed() > timeout)
            {
                return;
            }
            if self.ignore.ignores(path) {
                return;
            }
            if !type_matches_file(path, request.file_type.as_deref()) {
                return;
            }
            // Glob 过滤
            if !matches_glob_filter(path, &search_root, &request.glob) {
                return;
            }
            let Some(content) = read_grep_text(path) else {
                return;
            };
            if request.multiline {
                for match_start in pattern.match_starts(&content) {
                    let line_number = line_number_at(&content, match_start);
                    let line = line_at_number(&content, line_number)
                        .map(|line| display_grep_line(&line))
                        .unwrap_or_default();
                    matches.push(GrepMatch {
                        path: path.to_path_buf(),
                        line_number,
                        line,
                        context_lines: Vec::new(),
                    });
                }
                return;
            }
            let lines: Vec<&str> = content.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                if pattern.is_match(line) {
                    // 收集上下文行
                    let mut context_lines = Vec::new();
                    if before_ctx > 0 || after_ctx > 0 {
                        let start = index.saturating_sub(before_ctx);
                        let end = (index + after_ctx + 1).min(lines.len());
                        for (ci, ctx_line) in lines.iter().enumerate().take(end).skip(start) {
                            if ci != index {
                                context_lines.push((ci + 1, display_grep_line(ctx_line)));
                            }
                        }
                    }
                    matches.push(GrepMatch {
                        path: path.to_path_buf(),
                        line_number: index + 1,
                        line: display_grep_line(line),
                        context_lines,
                    });
                }
            }
        })?;
        if request
            .timeout
            .is_some_and(|timeout| started_at.elapsed() > timeout)
        {
            return Err(SearchError::TimedOut);
        }
        matches.sort_by_key(|item| (item.path.to_string_lossy().to_string(), item.line_number));
        // 应用 offset
        if request.offset > 0 {
            matches = matches.into_iter().skip(request.offset).collect();
        }
        // 截断到 limit
        matches.truncate(request.limit);
        Ok(matches)
    }

    /// 执行 Grep 并返回文件路径列表。
    ///
    /// `request` 是搜索请求；返回值是包含匹配的文件路径列表。
    pub fn search_files(&self, request: GrepRequest) -> Result<Vec<PathBuf>, SearchError> {
        if request.query.is_empty() {
            return Err(SearchError::InvalidInput {
                reason: t("search.grepQueryCannotBeEmpty").to_string(),
            });
        }
        let root = self.guard.guard_resolve(&request.root)?.normalized;
        let search_root = grep_relative_root(&root);
        if request.cancelled {
            return Err(SearchError::Cancelled);
        }
        let started_at = Instant::now();
        let pattern = build_search_pattern(&request)?;
        let mut files = Vec::new();
        visit_grep_files(&root, &mut |path| {
            if request
                .timeout
                .is_some_and(|timeout| started_at.elapsed() > timeout)
            {
                return;
            }
            if self.ignore.ignores(path) {
                return;
            }
            if !type_matches_file(path, request.file_type.as_deref()) {
                return;
            }
            // Glob 过滤
            if !matches_glob_filter(path, &search_root, &request.glob) {
                return;
            }
            let Some(content) = read_grep_text(path) else {
                return;
            };
            if request.multiline {
                if pattern.is_match(&content) {
                    files.push(path.to_path_buf());
                }
                return;
            }
            for line in content.lines() {
                if pattern.is_match(line) {
                    files.push(path.to_path_buf());
                    break;
                }
            }
        })?;
        if request
            .timeout
            .is_some_and(|timeout| started_at.elapsed() > timeout)
        {
            return Err(SearchError::TimedOut);
        }
        files.sort_by(|left, right| {
            grep_mtime(right)
                .cmp(&grep_mtime(left))
                .then_with(|| left.to_string_lossy().cmp(&right.to_string_lossy()))
        });
        Ok(files)
    }

    /// 执行 Grep 并返回每个文件的匹配计数。
    ///
    /// `request` 是搜索请求；返回值是文件路径和匹配计数的列表。
    pub fn search_count(&self, request: GrepRequest) -> Result<Vec<GrepCountResult>, SearchError> {
        if request.query.is_empty() {
            return Err(SearchError::InvalidInput {
                reason: t("search.grepQueryCannotBeEmpty").to_string(),
            });
        }
        let root = self.guard.guard_resolve(&request.root)?.normalized;
        let search_root = grep_relative_root(&root);
        if request.cancelled {
            return Err(SearchError::Cancelled);
        }
        let started_at = Instant::now();
        let pattern = build_search_pattern(&request)?;
        let mut results = Vec::new();
        visit_grep_files(&root, &mut |path| {
            if request
                .timeout
                .is_some_and(|timeout| started_at.elapsed() > timeout)
            {
                return;
            }
            if self.ignore.ignores(path) {
                return;
            }
            if !type_matches_file(path, request.file_type.as_deref()) {
                return;
            }
            // Glob 过滤
            if !matches_glob_filter(path, &search_root, &request.glob) {
                return;
            }
            let Some(content) = read_grep_text(path) else {
                return;
            };
            let count = if request.multiline {
                pattern.match_starts(&content).len()
            } else {
                content
                    .lines()
                    .filter(|line| pattern.is_match(line))
                    .count()
            };
            if count > 0 {
                results.push(GrepCountResult {
                    path: path.to_path_buf(),
                    count,
                });
            }
        })?;
        if request
            .timeout
            .is_some_and(|timeout| started_at.elapsed() > timeout)
        {
            return Err(SearchError::TimedOut);
        }
        results.sort_by_key(|item| item.path.to_string_lossy().to_string());
        Ok(results)
    }
}

/// 构造搜索模式。
///
/// `request` 包含大小写、多行和正则开关；返回值会在正则语法错误时失败。
fn build_search_pattern(request: &GrepRequest) -> Result<SearchPattern, SearchError> {
    if request.regex_like {
        SearchPattern::regex(
            request.query.clone(),
            !request.case_sensitive,
            request.multiline,
        )
        .map_err(|error| SearchError::InvalidInput {
            reason: t_with_params("search.grepInvalidRegex", &[("error", &error.to_string())]),
        })
    } else if request.case_sensitive {
        Ok(SearchPattern::literal(request.query.clone()))
    } else {
        Ok(SearchPattern::case_insensitive(request.query.clone()))
    }
}

/// 读取 Grep 文本候选内容。
///
/// 对齐 ripgrep 默认行为：非 UTF-8 或包含 NUL 字节的二进制内容不参与搜索。
fn read_grep_text(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    if content.contains('\0') {
        None
    } else {
        Some(content)
    }
}

/// 计算字节位置所在的一基行号。
///
/// `content` 是完整文件内容；`byte_index` 是匹配起点。
fn line_number_at(content: &str, byte_index: usize) -> usize {
    content[..byte_index.min(content.len())].split('\n').count()
}

/// 获取一基行号对应的文本行。
///
/// `content` 是完整文件内容；`line_number` 是一基行号。
fn line_at_number(content: &str, line_number: usize) -> Option<String> {
    content
        .lines()
        .nth(line_number.saturating_sub(1))
        .map(str::to_string)
}

/// 对齐 TS GrepTool 调用 ripgrep 时传入的 `--max-columns 500`。
///
/// ripgrep 对超过列限制的输出行返回固定占位文本，而不是返回整条长行。
fn display_grep_line(line: &str) -> String {
    if line.chars().count() > MAX_COLUMNS {
        OMITTED_LONG_LINE.to_string()
    } else {
        line.to_string()
    }
}

/// 访问 Grep 搜索目标中的文件。
///
/// `root` 可以是单个文件或目录。TS GrepTool 允许 `path` 指向文件；
/// 因此这里在文件路径上直接调用 visitor，在目录路径上复用递归访问。
fn visit_grep_files(root: &Path, visitor: &mut dyn FnMut(&Path)) -> Result<(), SearchError> {
    if root.is_file() {
        visitor(root);
        return Ok(());
    }
    for entry in fs::read_dir(root).map_err(|error| SearchError::Io {
        context: t("search.readSearchDirectoryFailed").to_string(),
        source: error,
    })? {
        let entry = entry.map_err(|error| SearchError::Io {
            context: t("search.readDirectoryEntryFailed").to_string(),
            source: error,
        })?;
        let path = entry.path();
        if path.is_dir() {
            if is_vcs_directory(&path) {
                continue;
            }
            visit_grep_files(&path, visitor)?;
        } else if path.is_file() {
            visitor(&path);
        }
    }
    Ok(())
}

/// 判断目录是否为 Grep 默认排除的版本控制目录。
///
/// `path` 是候选目录路径；返回值只检查目录名，不读取目录内容。
fn is_vcs_directory(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| VCS_DIRECTORIES_TO_EXCLUDE.contains(&name))
}

/// 读取 Grep files_with_matches 模式排序使用的修改时间。
///
/// TS GrepTool 在 `files_with_matches` 模式对匹配文件按 mtime 新到旧排序，
/// mtime 不可读时按 0 处理。
fn grep_mtime(path: &Path) -> SystemTime {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// 计算 Grep glob 过滤使用的相对根目录。
///
/// 当搜索目标是文件时，TS fallback 会以文件所在目录作为相对根；
/// 这样 `glob: "*.rs"` 能匹配传入的单个 `main.rs`。
fn grep_relative_root(root: &Path) -> PathBuf {
    if root.is_file() {
        root.parent().unwrap_or(root).to_path_buf()
    } else {
        root.to_path_buf()
    }
}

/// 判断文件是否匹配 TS GrepTool 的 `type` 过滤。
///
/// `path` 是候选文件路径；`file_type` 是模型输入中的类型名。
/// 该函数复刻 TS fallback 中的扩展名别名表，不访问文件系统。
fn type_matches_file(path: &std::path::Path, file_type: Option<&str>) -> bool {
    let Some(file_type) = file_type else {
        return true;
    };
    let normalized_type = file_type
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if normalized_type.is_empty() {
        return true;
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let aliases: &[&str] = match normalized_type.as_str() {
        "js" => &["js", "jsx", "mjs", "cjs"],
        "ts" => &["ts", "tsx", "mts", "cts"],
        "py" => &["py"],
        "rust" => &["rs"],
        "go" => &["go"],
        "java" => &["java"],
        "json" => &["json"],
        "markdown" | "md" => &["md", "markdown"],
        other => return extension == other,
    };
    aliases.iter().any(|alias| *alias == extension)
}

/// 检查文件是否匹配 glob 过滤条件。
///
/// `path` 是文件路径；`root` 是搜索根目录；`glob_pattern` 是 glob 模式。
fn matches_glob_filter(
    path: &std::path::Path,
    root: &std::path::Path,
    glob_pattern: &Option<String>,
) -> bool {
    let Some(pattern) = glob_pattern else {
        return true;
    };
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let patterns = split_grep_glob_patterns(pattern);
    let mut has_include = false;
    let mut include_matched = false;
    for pattern in patterns {
        if let Some(exclude_pattern) = pattern.strip_prefix('!') {
            if crate::glob::glob_matches(exclude_pattern, &relative) {
                return false;
            }
            continue;
        }
        has_include = true;
        if crate::glob::glob_matches(&pattern, &relative) {
            include_matched = true;
        }
    }
    !has_include || include_matched
}

/// 拆分 Grep glob 过滤表达式。
///
/// TS GrepTool 会先按空白拆分，再对不含花括号的片段按逗号拆分；
/// 含 `{}` 的片段保持完整，避免破坏 `*.{ts,tsx}` 这类表达式。
fn split_grep_glob_patterns(patterns: &str) -> Vec<String> {
    patterns
        .split_whitespace()
        .flat_map(|raw_pattern| {
            if raw_pattern.contains('{') && raw_pattern.contains('}') {
                vec![raw_pattern.to_string()]
            } else {
                raw_pattern
                    .split(',')
                    .filter(|pattern| !pattern.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "{name}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn grep_request(root: PathBuf, limit: usize) -> GrepRequest {
        GrepRequest {
            root,
            query: "PoemAI".to_string(),
            case_sensitive: true,
            regex_like: true,
            multiline: false,
            limit,
            timeout: Some(Duration::from_secs(5)),
            cancelled: false,
            output_mode: GrepOutputMode::FilesWithMatches,
            after_context: 0,
            before_context: 0,
            context: 0,
            glob: None,
            file_type: None,
            offset: 0,
        }
    }

    #[test]
    fn files_and_count_collect_all_before_sorting_and_protocol_pagination() {
        let root = temp_root("poem_search_grep_sorted_full_collection");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("z.txt"), "PoemAI\n").unwrap();
        std::thread::sleep(Duration::from_millis(25));
        fs::write(root.join("a.txt"), "PoemAI\n").unwrap();
        std::thread::sleep(Duration::from_millis(25));
        fs::write(root.join("m.txt"), "PoemAI\nPoemAI\n").unwrap();

        let tool = GrepTool::new(PathGuard::new([root.clone()]).unwrap(), IgnoreRules::new());

        let files = tool.search_files(grep_request(root.clone(), 1)).unwrap();
        assert_eq!(
            files
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["m.txt", "a.txt", "z.txt"]
        );

        let counts = tool.search_count(grep_request(root, 1)).unwrap();
        assert_eq!(
            counts
                .iter()
                .map(|item| {
                    (
                        item.path.file_name().unwrap().to_string_lossy().to_string(),
                        item.count,
                    )
                })
                .collect::<Vec<_>>(),
            vec![
                ("a.txt".to_string(), 1),
                ("m.txt".to_string(), 2),
                ("z.txt".to_string(), 1),
            ]
        );
    }

    #[test]
    fn grep_skips_nul_binary_content_like_ripgrep_default() {
        let root = temp_root("poem_search_grep_binary_skip");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("binary.txt"), b"PoemAI\0tail").unwrap();
        fs::write(root.join("text.txt"), "PoemAI text\n").unwrap();

        let tool = GrepTool::new(PathGuard::new([root.clone()]).unwrap(), IgnoreRules::new());

        let files = tool.search_files(grep_request(root.clone(), 10)).unwrap();
        assert_eq!(
            files
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["text.txt"]
        );

        let content_matches = tool.search(grep_request(root.clone(), 10)).unwrap();
        assert_eq!(
            content_matches
                .iter()
                .map(|item| item.path.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["text.txt"]
        );

        let counts = tool.search_count(grep_request(root, 10)).unwrap();
        assert_eq!(
            counts
                .iter()
                .map(|item| item.path.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["text.txt"]
        );
    }

    #[test]
    fn content_mode_applies_offset_after_collecting_and_sorting_all_matches() {
        let root = temp_root("poem_search_grep_content_offset_full_collection");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("z.txt"), "PoemAI z\n").unwrap();
        fs::write(root.join("a.txt"), "PoemAI a\n").unwrap();
        fs::write(root.join("m.txt"), "PoemAI m\n").unwrap();

        let tool = GrepTool::new(PathGuard::new([root.clone()]).unwrap(), IgnoreRules::new());
        let mut request = grep_request(root, 1);
        request.output_mode = GrepOutputMode::Content;
        request.offset = 2;

        let matches = tool.search(request).unwrap();

        assert_eq!(
            matches
                .iter()
                .map(|item| (
                    item.path.file_name().unwrap().to_string_lossy().to_string(),
                    item.line.clone(),
                ))
                .collect::<Vec<_>>(),
            vec![("z.txt".to_string(), "PoemAI z".to_string())]
        );
    }
    #[test]
    fn multiline_literal_unicode_lowercase_expansion_uses_original_offsets() {
        let root = temp_root("poem_search_unicode_offsets");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("unicode.txt"), "İ中\nİ中\n").unwrap();
        let tool = GrepTool::new(PathGuard::new([root.clone()]).unwrap(), IgnoreRules::new());
        let mut request = grep_request(root, 10);
        request.query = "中".into();
        request.case_sensitive = false;
        request.regex_like = false;
        request.multiline = true;
        request.output_mode = GrepOutputMode::Content;
        let matches = tool.search(request).unwrap();
        assert_eq!(
            matches
                .iter()
                .map(|item| item.line_number)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
    }
}
