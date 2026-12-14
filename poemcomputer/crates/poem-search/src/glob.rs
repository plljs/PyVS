//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：glob.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{IgnoreRules, SearchError};
use poem_i18n::t;
use poem_permission::PathGuard;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Glob 请求。
///
/// 请求包含搜索根目录、通配模式和最大结果数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobRequest {
    /// 搜索根目录。
    pub root: PathBuf,
    /// 通配模式，支持 `*`、`?` 和 `**` 片段。
    pub pattern: String,
    /// 最大结果数。
    pub limit: usize,
    /// 是否取消搜索。
    pub cancelled: bool,
}

/// Glob 搜索结果。
///
/// 结果包含匹配的路径列表和搜索耗时。
#[derive(Debug, Clone)]
pub struct GlobResult {
    /// 匹配的路径列表。
    pub paths: Vec<PathBuf>,
    /// 搜索耗时。
    pub duration: Duration,
}

/// Glob 工具。
///
/// 工具递归扫描守卫允许的根目录，并返回排序后的路径。
#[derive(Debug, Clone)]
pub struct GlobTool {
    /// 路径守卫。
    guard: PathGuard,
    /// 忽略规则。
    ignore: IgnoreRules,
    /// Glob 行为配置。
    config: GlobConfig,
}

/// Glob 行为配置。
///
/// 该结构承接旧 TS `utils/glob.ts` 的环境开关，生产默认从进程环境采集一次，
/// 测试和上层配置层可以显式注入，避免搜索过程散落读取环境变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobConfig {
    /// 是否包含隐藏文件和隐藏目录。
    pub include_hidden: bool,
    /// 是否尊重 `.gitignore` 和 `.ignore` 文件。
    ///
    /// 旧 TS 默认传递 ripgrep `--no-ignore`，也就是默认不尊重 ignore 文件；
    /// 只有显式设置 `POEM_CODE_GLOB_NO_IGNORE=false` 时才恢复 ignore 文件过滤。
    pub respect_ignore_files: bool,
}

impl GlobTool {
    /// 创建 Glob 工具。
    ///
    /// `guard` 是路径守卫；`ignore` 是忽略规则。
    pub fn new(guard: PathGuard, ignore: IgnoreRules) -> Self {
        Self::with_config(guard, ignore, GlobConfig::from_env())
    }

    /// 使用显式配置创建 Glob 工具。
    ///
    /// `config` 是上层配置快照；返回值不会在搜索过程中再读取进程环境。
    pub fn with_config(guard: PathGuard, ignore: IgnoreRules, config: GlobConfig) -> Self {
        Self {
            guard,
            ignore,
            config,
        }
    }

    /// 返回路径守卫的引用。
    ///
    /// 用于工具层在 `requires_permission` 中检查路径是否在允许根目录内，
    /// 避免路径校验在 execute 内部直接失败而绕过权限请求流程。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }

    /// 执行 Glob。
    ///
    /// `request` 是搜索请求；返回值按修改时间从旧到新排序，修改时间相同时按路径排序。
    pub fn search(&self, request: GlobRequest) -> Result<Vec<PathBuf>, SearchError> {
        let result = self.search_with_duration(request)?;
        Ok(result.paths)
    }

    /// 执行 Glob 并返回耗时信息。
    ///
    /// `request` 是搜索请求；返回值包含路径列表和搜索耗时。
    pub fn search_with_duration(&self, request: GlobRequest) -> Result<GlobResult, SearchError> {
        if request.pattern.trim().is_empty() {
            return Err(SearchError::InvalidInput {
                reason: t("search.globPatternCannotBeEmpty").to_string(),
            });
        }
        if request.cancelled {
            return Err(SearchError::Cancelled);
        }
        let started_at = Instant::now();
        let (root, pattern) = glob_search_root_and_pattern(&request.root, &request.pattern);
        let root = self.guard.guard_resolve(&root)?.normalized;
        let include_hidden = self.config.include_hidden;
        let mut ignore = self.ignore.clone();
        if self.config.respect_ignore_files {
            let directory_ignore = IgnoreRules::from_directory(&root);
            ignore.patterns.extend(directory_ignore.patterns);
            ignore.fragments.extend(directory_ignore.fragments);
        }
        let mut results = Vec::new();
        visit_glob_files(&root, include_hidden, &mut |path| {
            if !ignore.ignores(path) && glob_filter_matches(&pattern, &relative_text(&root, path)) {
                results.push(path.to_path_buf());
            }
        })?;
        results.sort_by(|left, right| {
            glob_mtime(left)
                .cmp(&glob_mtime(right))
                .then_with(|| left.to_string_lossy().cmp(&right.to_string_lossy()))
        });
        results.truncate(request.limit);
        let duration = started_at.elapsed();
        Ok(GlobResult {
            paths: results,
            duration,
        })
    }
}

impl Default for GlobConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl GlobConfig {
    /// 从进程环境采集 Glob 配置快照。
    ///
    /// 旧 TS 使用 `isEnvTruthy(process.env.POEM_CODE_GLOB_HIDDEN || 'true')`：
    /// 未设置时默认包含 hidden，只有显式非 truthy 值才禁用 `--hidden`。
    pub fn from_env() -> Self {
        Self {
            include_hidden: include_hidden_from_value(std::env::var("POEM_CODE_GLOB_HIDDEN").ok()),
            respect_ignore_files: respect_ignore_files_from_no_ignore_value(
                std::env::var("POEM_CODE_GLOB_NO_IGNORE").ok(),
            ),
        }
    }

    /// 从显式 hidden 值创建配置。
    ///
    /// `hidden` 是配置层或测试注入的原始值；返回值对齐 TS truthy 规则。
    pub fn from_hidden_value(hidden: Option<&str>) -> Self {
        Self::from_env_values(hidden, None)
    }

    /// 从显式环境值创建配置。
    ///
    /// `hidden` 和 `no_ignore` 是配置层或测试注入的原始值；返回值对齐 TS
    /// `isEnvTruthy(value || 'true')` 规则。
    pub fn from_env_values(hidden: Option<&str>, no_ignore: Option<&str>) -> Self {
        Self {
            include_hidden: include_hidden_from_value(hidden.map(ToString::to_string)),
            respect_ignore_files: respect_ignore_files_from_no_ignore_value(
                no_ignore.map(ToString::to_string),
            ),
        }
    }
}

/// 计算 Glob 实际搜索根目录和相对匹配模式。
///
/// `root` 是工具调用传入的搜索目录；`pattern` 是 glob 模式。
/// 当 pattern 是绝对路径时，对齐 TS `extractGlobBaseDirectory`：
/// 取第一个 glob 特殊字符之前的静态目录作为搜索根，
/// 剩余文件名/相对模式用于匹配 ripgrep 风格的相对路径。
fn glob_search_root_and_pattern(root: &Path, pattern: &str) -> (PathBuf, String) {
    let pattern_path = Path::new(pattern);
    if !pattern_path.is_absolute() {
        return (root.to_path_buf(), pattern.to_string());
    }
    let (base_dir, relative_pattern) = extract_glob_base_directory(pattern);
    (base_dir, relative_pattern)
}

/// 从绝对 glob 模式提取静态根目录和相对模式。
///
/// `pattern` 是绝对 glob 字符串；返回值是搜索根目录和相对 glob。
fn extract_glob_base_directory(pattern: &str) -> (PathBuf, String) {
    let first_glob = pattern
        .char_indices()
        .find(|(_, ch)| matches!(ch, '*' | '?' | '[' | '{'))
        .map(|(index, _)| index);
    let Some(first_glob) = first_glob else {
        let path = Path::new(pattern);
        let base = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let file = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(pattern)
            .to_string();
        return (base, file);
    };
    let static_prefix = &pattern[..first_glob];
    let last_separator = static_prefix
        .rfind(['/', '\\'])
        .unwrap_or(static_prefix.len());
    let base_text = if last_separator == 0 {
        static_prefix[..=0].to_string()
    } else {
        let candidate = &static_prefix[..last_separator];
        if candidate.len() == 2 && candidate.as_bytes()[1] == b':' {
            format!("{candidate}\\")
        } else {
            candidate.to_string()
        }
    };
    let relative_start = if last_separator < pattern.len() {
        last_separator + 1
    } else {
        last_separator
    };
    (
        PathBuf::from(base_text),
        pattern[relative_start..].replace('\\', "/"),
    )
}

/// 递归访问 Glob 搜索文件。
///
/// `root` 是根目录；`visitor` 是文件回调。
/// 该函数对齐 TS fallback：递归时跳过 `.git` 目录。
fn visit_glob_files(
    root: &Path,
    include_hidden: bool,
    visitor: &mut dyn FnMut(&Path),
) -> Result<(), SearchError> {
    for entry in fs::read_dir(root).map_err(|error| SearchError::Io {
        context: t("search.readSearchDirectoryFailed").to_string(),
        source: error,
    })? {
        let entry = entry.map_err(|error| SearchError::Io {
            context: t("search.readDirectoryEntryFailed").to_string(),
            source: error,
        })?;
        let path = entry.path();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if !include_hidden && file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if file_name == ".git" {
                continue;
            }
            visit_glob_files(&path, include_hidden, visitor)?;
        } else if path.is_file() {
            visitor(&path);
        }
    }
    Ok(())
}

/// 读取 Glob 排序使用的修改时间。
///
/// 当元数据不可读时返回 `UNIX_EPOCH`，与 TS fallback 中 mtime 失败时置 0 对齐。
fn glob_mtime(path: &Path) -> SystemTime {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// 按 TS truthy 规则解析 hidden 开关。
fn include_hidden_from_value(value: Option<String>) -> bool {
    truthy_with_default_true(value)
}

/// 按 TS `POEM_CODE_GLOB_NO_IGNORE || 'true'` 规则解析 ignore 文件开关。
fn respect_ignore_files_from_no_ignore_value(value: Option<String>) -> bool {
    !truthy_with_default_true(value)
}

/// 按旧 TS `isEnvTruthy(value || 'true')` 规则解析布尔开关。
fn truthy_with_default_true(value: Option<String>) -> bool {
    match value {
        Some(value) if !value.is_empty() => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        _ => true,
    }
}

/// 递归访问文件。
///
/// `root` 是根目录；`visitor` 是文件回调。
pub fn visit_files(root: &Path, visitor: &mut dyn FnMut(&Path)) -> Result<(), SearchError> {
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
            visit_files(&path, visitor)?;
        } else if path.is_file() {
            visitor(&path);
        }
    }
    Ok(())
}

/// 计算相对路径文本。
fn relative_text(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// 判断 glob 是否匹配文本。
///
/// `pattern` 支持 `*` 匹配单层目录内任意字符序列，`?` 匹配单字符。
/// `**` 匹配零个或多个完整目录层级（含路径分隔符）。
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    if let Some(expanded_patterns) = expand_brace_alternation(pattern) {
        return expanded_patterns
            .iter()
            .any(|pattern| glob_matches(pattern, text));
    }
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let text_chars: Vec<char> = text.chars().collect();
    glob_matches_recursive(&pattern_chars, &text_chars)
}

/// 判断 TS GlobTool 单个 `--glob` 参数是否保留候选路径。
///
/// ripgrep 支持 `--glob '!pattern'` 表示排除该模式；GlobTool 的 `pattern`
/// 不会像 Grep `glob` 参数一样按空白拆分，因此这里只处理整个 pattern 的前导 `!`。
fn glob_filter_matches(pattern: &str, text: &str) -> bool {
    if let Some(exclude_pattern) = pattern.strip_prefix('!') {
        !glob_matches(exclude_pattern, text)
    } else {
        glob_matches(pattern, text)
    }
}

/// 展开 TS picomatch/ripgrep 常用的单层 `{a,b}` brace alternation。
///
/// 返回 `None` 表示 pattern 不含可展开的大括号；空候选或嵌套大括号保持字面语义。
fn expand_brace_alternation(pattern: &str) -> Option<Vec<String>> {
    let mut start = None;
    let mut end = None;
    let mut depth = 0usize;
    for (index, character) in pattern.char_indices() {
        match character {
            '{' => {
                if depth == 0 {
                    start = Some(index);
                } else {
                    return None;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    end = Some(index);
                    break;
                }
            }
            '}' => return None,
            _ => {}
        }
    }
    let (Some(start), Some(end)) = (start, end) else {
        return None;
    };
    let before = &pattern[..start];
    let inside = &pattern[start + 1..end];
    let after = &pattern[end + 1..];
    if inside.is_empty() || !inside.contains(',') {
        return None;
    }
    let alternatives = inside.split(',').collect::<Vec<_>>();
    if alternatives
        .iter()
        .any(|alternative| alternative.is_empty())
    {
        return None;
    }
    Some(
        alternatives
            .into_iter()
            .map(|alternative| format!("{before}{alternative}{after}"))
            .collect(),
    )
}

/// 递归 glob 匹配。
///
/// 当 pattern 包含 `**` 时，将其拆分为前缀和后缀段，
/// 前缀必须匹配 text 开头，后缀递归匹配 text 的每个后缀位置。
/// `**` 匹配零个或多个完整目录层级。
fn glob_matches_recursive(pattern: &[char], text: &[char]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    // 查找 ** 位置（需要两个连续的 *）
    if let Some(double_star_pos) = find_double_star(pattern) {
        let prefix = &pattern[..double_star_pos];
        let suffix_start = double_star_pos + 2;
        // ** 后面的 / 是目录分隔符，需要从 suffix 中剥离
        let suffix = if suffix_start < pattern.len() && pattern[suffix_start] == '/' {
            &pattern[suffix_start + 1..]
        } else {
            &pattern[suffix_start..]
        };
        // ** 匹配零个或多个完整目录层级
        // 外层循环：找到前缀匹配的位置
        for i in 0..=text.len() {
            if !wildcard_match_slice(prefix, &text[..i]) {
                continue;
            }
            // 内层循环：** 消耗 text[i..j] 作为目录路径
            // 必须是空路径、以 / 结尾的目录路径、或者 suffix 为空（** 在末尾）
            for j in i..=text.len() {
                if (j == i || text[j - 1] == '/' || suffix.is_empty())
                    && glob_matches_recursive(suffix, &text[j..])
                {
                    return true;
                }
            }
        }
        false
    } else {
        wildcard_match_slice(pattern, text)
    }
}

/// 在 pattern 中查找 ** 的位置。
///
/// 返回第一个 `**`（两个连续 `*`）的起始索引。
fn find_double_star(pattern: &[char]) -> Option<usize> {
    (0..pattern.len().saturating_sub(1)).find(|&i| pattern[i] == '*' && pattern[i + 1] == '*')
}

/// 单层通配符匹配（不含 `**`）。
///
/// `*` 匹配任意字符序列（不含路径分隔符 /），`?` 匹配单字符（不含 /）。
/// 字面量字符（包括 /）正常匹配。
fn wildcard_match_slice(pattern: &[char], text: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star = None;
    let mut match_index = 0;
    while ti < text.len() {
        if pi < pattern.len() && pattern[pi] == '*' {
            // * 记录回溯点，但不匹配 /
            if text[ti] == '/' {
                if let Some(star_index) = star {
                    pi = star_index + 1;
                    match_index += 1;
                    ti = match_index;
                } else {
                    return false;
                }
            } else {
                star = Some(pi);
                match_index = ti;
                pi += 1;
            }
        } else if pi < pattern.len() && pattern[pi] == '?' && text[ti] != '/' {
            // ? 匹配单个非 / 字符
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '[' && text[ti] != '/' {
            if let Some((class_end, matched)) = match_character_class(pattern, pi, text[ti]) {
                if matched {
                    pi = class_end + 1;
                    ti += 1;
                } else if let Some(star_index) = star {
                    pi = star_index + 1;
                    match_index += 1;
                    if match_index > 0 && text[match_index - 1] == '/' {
                        return false;
                    }
                    ti = match_index;
                } else {
                    return false;
                }
            } else if pattern[pi] == text[ti] {
                pi += 1;
                ti += 1;
            } else if let Some(star_index) = star {
                pi = star_index + 1;
                match_index += 1;
                if match_index > 0 && text[match_index - 1] == '/' {
                    return false;
                }
                ti = match_index;
            } else {
                return false;
            }
        } else if pi < pattern.len() && pattern[pi] == text[ti] {
            // 字面量匹配（包括 /）
            pi += 1;
            ti += 1;
        } else if let Some(star_index) = star {
            // 回溯到最近的 * 位置，让 * 多匹配一个字符
            pi = star_index + 1;
            match_index += 1;
            // * 不能匹配路径分隔符 /
            if match_index > 0 && text[match_index - 1] == '/' {
                return false;
            }
            ti = match_index;
        } else {
            return false;
        }
    }
    // 跳过尾部的 *
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// 匹配 glob 字符类。
///
/// 支持 `[abc]`、`[a-z]`、`[!a-z]` 和 `[^a-z]`。返回字符类结束位置和是否命中；
/// 如果 `[` 没有对应 `]`，返回 None，让调用方按字面量处理。
fn match_character_class(
    pattern: &[char],
    start_index: usize,
    candidate: char,
) -> Option<(usize, bool)> {
    let mut index = start_index + 1;
    if index >= pattern.len() {
        return None;
    }
    let negated = matches!(pattern[index], '!' | '^');
    if negated {
        index += 1;
    }
    if index >= pattern.len() {
        return None;
    }
    let mut matched = false;
    let mut saw_item = false;
    while index < pattern.len() {
        if pattern[index] == ']' && saw_item {
            return Some((index, if negated { !matched } else { matched }));
        }
        if index + 2 < pattern.len() && pattern[index + 1] == '-' && pattern[index + 2] != ']' {
            saw_item = true;
            let start = pattern[index];
            let end = pattern[index + 2];
            if start <= candidate && candidate <= end {
                matched = true;
            }
            index += 3;
        } else {
            saw_item = true;
            if pattern[index] == candidate {
                matched = true;
            }
            index += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::glob_matches;
    use poem_permission::PathGuard;
    use std::path::PathBuf;

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "{name}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// 校验基础单层通配。
    #[test]
    fn matches_single_star_within_directory() {
        assert!(glob_matches("*.rs", "lib.rs"));
        assert!(glob_matches("src/*.rs", "src/lib.rs"));
        assert!(!glob_matches("*.rs", "src/lib.rs"));
        assert!(!glob_matches("src/*.ts", "src/lib.rs"));
    }

    /// 校验 ** 匹配零个目录层级。
    #[test]
    fn matches_double_star_zero_levels() {
        assert!(glob_matches("src/**/mod.rs", "src/mod.rs"));
    }

    /// 校验 ** 匹配一个目录层级。
    #[test]
    fn matches_double_star_one_level() {
        assert!(glob_matches("**/*.rs", "src/lib.rs"));
        assert!(glob_matches("src/**/mod.rs", "src/a/mod.rs"));
    }

    /// 校验 ** 匹配多个目录层级。
    #[test]
    fn matches_double_star_multiple_levels() {
        assert!(glob_matches("**/*.rs", "a/b/c/lib.rs"));
        assert!(glob_matches("src/**/mod.rs", "src/a/b/c/mod.rs"));
    }

    /// 校验 ** 在 pattern 末尾。
    #[test]
    fn matches_double_star_at_end() {
        assert!(glob_matches("src/**", "src/a/b/c.rs"));
        assert!(glob_matches("src/**", "src/"));
    }

    /// 校验 ? 通配符。
    #[test]
    fn matches_question_mark() {
        assert!(glob_matches("?.rs", "a.rs"));
        assert!(!glob_matches("?.rs", "ab.rs"));
    }

    /// 校验 brace alternation 对齐 TS picomatch/ripgrep 常见语法。
    #[test]
    fn matches_brace_alternation() {
        assert!(glob_matches("*.{ts,tsx}", "index.ts"));
        assert!(glob_matches("*.{ts,tsx}", "index.tsx"));
        assert!(!glob_matches("*.{ts,tsx}", "index.js"));
        assert!(glob_matches("src/**/*.{js,jsx}", "src/app/page.jsx"));
    }

    /// 校验字符类语法对齐 TS picomatch/ripgrep 常见行为。
    #[test]
    fn matches_character_classes() {
        assert!(glob_matches("file[0-9].ts", "file7.ts"));
        assert!(glob_matches("file[abc].ts", "fileb.ts"));
        assert!(glob_matches("file[!0-9].ts", "filex.ts"));
        assert!(glob_matches("file[^0-9].ts", "filex.ts"));
        assert!(!glob_matches("file[0-9].ts", "filex.ts"));
        assert!(!glob_matches("file[!0-9].ts", "file7.ts"));
        assert!(!glob_matches("[ab].rs", "/rs"));
    }

    /// 校验精确匹配。
    #[test]
    fn matches_exact() {
        assert!(glob_matches("lib.rs", "lib.rs"));
        assert!(!glob_matches("lib.rs", "mod.rs"));
    }

    /// 校验空 pattern 只匹配空 text。
    #[test]
    fn matches_empty_pattern() {
        assert!(glob_matches("", ""));
        assert!(!glob_matches("", "a"));
    }

    /// 校验 ? 不匹配路径分隔符。
    #[test]
    fn question_mark_does_not_match_separator() {
        assert!(!glob_matches("?.rs", "/rs"));
    }

    /// 校验 * 不匹配路径分隔符。
    #[test]
    fn single_star_does_not_cross_directory() {
        assert!(!glob_matches("*.rs", "src/lib.rs"));
        assert!(glob_matches("**/*.rs", "src/lib.rs"));
    }

    /// 校验 **/*.rs 匹配深层嵌套。
    #[test]
    fn matches_deep_nested_rs_files() {
        assert!(glob_matches("**/*.rs", "crates/poem-tools/src/lib.rs"));
        assert!(!glob_matches("**/*.rs", "crates/poem-tools/src/lib.ts"));
    }

    /// 校验 src/**/mod.rs 匹配中间任意层级。
    #[test]
    fn matches_src_mod_with_intermediate_dirs() {
        assert!(glob_matches("src/**/mod.rs", "src/views/mod.rs"));
        assert!(glob_matches("src/**/mod.rs", "src/a/b/c/mod.rs"));
        assert!(!glob_matches("src/**/mod.rs", "other/mod.rs"));
    }

    /// 校验取消请求会返回取消错误。
    #[test]
    fn cancelled_glob_fails() {
        use crate::SearchError;

        let root = std::env::temp_dir();
        let tool = super::GlobTool::new(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
        );
        let result = tool.search(super::GlobRequest {
            root,
            pattern: "*".to_string(),
            limit: 10,
            cancelled: true,
        });
        assert!(matches!(result, Err(SearchError::Cancelled)));
    }

    #[test]
    fn hidden_config_controls_dotfile_and_dotdir_results() {
        let root = temp_root("poem_search_glob_hidden_env");
        std::fs::create_dir_all(root.join(".hidden_dir")).unwrap();
        std::fs::write(root.join("visible.txt"), "visible\n").unwrap();
        std::fs::write(root.join(".hidden.txt"), "hidden\n").unwrap();
        std::fs::write(root.join(".hidden_dir").join("nested.txt"), "nested\n").unwrap();
        let tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_hidden_value(None),
        );

        let default_paths = tool
            .search(super::GlobRequest {
                root: root.clone(),
                pattern: "**/*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let default_names = default_paths
            .iter()
            .map(|path| {
                path.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        assert!(default_names.contains(&"visible.txt".to_string()));
        assert!(default_names.contains(&".hidden.txt".to_string()));
        assert!(default_names.contains(&".hidden_dir/nested.txt".to_string()));

        let filtered_tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_hidden_value(Some("false")),
        );
        let filtered_paths = tool
            .search(super::GlobRequest {
                root: root.clone(),
                pattern: "**/*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let default_again_names = filtered_paths
            .iter()
            .map(|path| {
                path.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        assert!(default_again_names.contains(&".hidden.txt".to_string()));

        let filtered_paths = filtered_tool
            .search(super::GlobRequest {
                root: root.clone(),
                pattern: "**/*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let filtered_names = filtered_paths
            .iter()
            .map(|path| {
                path.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        assert_eq!(filtered_names, vec!["visible.txt"]);
    }

    #[test]
    fn default_no_ignore_matches_legacy_and_keeps_gitignored_files() {
        let root = temp_root("poem_search_glob_no_ignore_default");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "ignored\n").unwrap();
        std::fs::write(root.join("kept.txt"), "kept\n").unwrap();

        let tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_env_values(None, None),
        );
        let paths = tool
            .search(super::GlobRequest {
                root: root.clone(),
                pattern: "*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let names = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(names.contains(&"ignored.txt".to_string()));
        assert!(names.contains(&"kept.txt".to_string()));
    }

    #[test]
    fn glob_results_sort_by_mtime_ascending_then_path_like_ts() {
        let root = temp_root("poem_search_glob_mtime_asc");
        std::fs::create_dir_all(&root).unwrap();
        let older = root.join("z_older.txt");
        let newer = root.join("a_newer.txt");
        std::fs::write(&older, "older\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&newer, "newer\n").unwrap();

        let tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_env_values(None, None),
        );
        let paths = tool
            .search(super::GlobRequest {
                root,
                pattern: "*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let names = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["z_older.txt", "a_newer.txt"]);
    }

    #[test]
    fn explicit_no_ignore_false_respects_gitignore_files() {
        let root = temp_root("poem_search_glob_no_ignore_false");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "ignored\n").unwrap();
        std::fs::write(root.join("kept.txt"), "kept\n").unwrap();

        let tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_env_values(None, Some("false")),
        );
        let paths = tool
            .search(super::GlobRequest {
                root,
                pattern: "*.txt".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let names = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["kept.txt"]);
    }

    #[test]
    fn explicit_no_ignore_false_respects_gitignore_negation_rules() {
        let root = temp_root("poem_search_glob_gitignore_negation");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".gitignore"), "*.txt\n!kept.txt\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "ignored\n").unwrap();
        std::fs::write(root.join("kept.txt"), "kept\n").unwrap();
        std::fs::write(root.join("other.rs"), "other\n").unwrap();

        let tool = super::GlobTool::with_config(
            PathGuard::new([root.clone()]).unwrap(),
            crate::IgnoreRules::new(),
            super::GlobConfig::from_env_values(None, Some("false")),
        );
        let paths = tool
            .search(super::GlobRequest {
                root,
                pattern: "*".to_string(),
                limit: 10,
                cancelled: false,
            })
            .unwrap();
        let names = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(names.contains(&"kept.txt".to_string()));
        assert!(names.contains(&"other.rs".to_string()));
        assert!(!names.contains(&"ignored.txt".to_string()));
    }

    #[test]
    fn empty_env_values_fall_back_to_legacy_true_defaults() {
        let config = super::GlobConfig::from_env_values(Some(""), Some(""));

        assert!(config.include_hidden);
        assert!(!config.respect_ignore_files);
    }
}
