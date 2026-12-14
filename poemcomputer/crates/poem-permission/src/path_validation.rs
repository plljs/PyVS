//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：path_validation.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 路径权限验证辅助。
//!
//! 本模块迁移 TS `utils/permissions/pathValidation.ts` 中不依赖 React、sandbox runtime
//! 或文件系统实现的纯安全规则。调用方仍负责传入已经解析过的工作目录权限上下文。

use std::path::{Path, PathBuf};

/// 文件操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOperationType {
    /// 读取文件或目录。
    Read,
    /// 写入已有文件。
    Write,
    /// 创建新文件。
    Create,
}

/// 路径预校验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPrecheck {
    /// 是否允许继续进行后续路径解析。
    pub allowed: bool,
    /// 清理后的路径文本。
    pub clean_path: String,
    /// 拒绝原因。
    pub reason: Option<String>,
}

/// 格式化目录列表。
///
/// `directories` 是需要展示的目录；返回值最多列出 5 个目录，其余以数量汇总。
pub fn format_directory_list(directories: &[String]) -> String {
    const MAX_DIRS_TO_LIST: usize = 5;
    if directories.len() <= MAX_DIRS_TO_LIST {
        return directories
            .iter()
            .map(|directory| format!("'{directory}'"))
            .collect::<Vec<_>>()
            .join(", ");
    }

    let first = directories
        .iter()
        .take(MAX_DIRS_TO_LIST)
        .map(|directory| format!("'{directory}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{first}, and {} more",
        directories.len().saturating_sub(MAX_DIRS_TO_LIST)
    )
}

/// 从 glob 模式中提取基础目录。
///
/// `path` 是可能包含 glob 字符的路径；返回值是第一个 glob 字符前的目录部分。
pub fn glob_base_directory(path: &str) -> String {
    let Some(glob_index) = path.find(['*', '?', '[', ']', '{', '}']) else {
        return path.to_string();
    };
    let before_glob = &path[..glob_index];
    let slash_index = before_glob.rfind('/').or_else(|| before_glob.rfind('\\'));
    match slash_index {
        Some(0) => "/".to_string(),
        Some(index) => before_glob[..index].to_string(),
        None => ".".to_string(),
    }
}

/// 展开安全的 `~` 路径。
///
/// `path` 是用户输入路径；`home_dir` 是调用方提供的用户主目录。
/// 只支持 `~`、`~/` 和 Windows `~\`，不支持 `~user` 这类 shell 特有扩展。
pub fn expand_tilde(path: &str, home_dir: &Path) -> String {
    if path == "~" {
        return home_dir.to_string_lossy().to_string();
    }
    if let Some(suffix) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return home_dir.join(suffix).to_string_lossy().to_string();
    }
    path.to_string()
}

/// 判断路径文本是否包含 glob 字符。
///
/// `path` 是清理后的路径文本；返回值用于禁止写入路径中的 glob。
pub fn contains_glob_pattern(path: &str) -> bool {
    path.contains(['*', '?', '[', ']', '{', '}'])
}

/// 判断路径是否包含 shell expansion 语法。
///
/// `path` 是清理后的路径文本；返回值覆盖 `$`、`%` 和 zsh `=` 扩展。
pub fn contains_shell_expansion(path: &str) -> bool {
    path.contains('$') || path.contains('%') || path.starts_with('=')
}

/// 判断路径是否是容易泄露凭据的 UNC 网络路径。
///
/// `path` 是用户输入路径；返回值为 true 时必须要求人工确认。
pub fn contains_vulnerable_unc_path(path: &str) -> bool {
    let text = path;
    if text.starts_with("\\\\?\\")
        || text.starts_with("\\\\.\\")
        || text.starts_with("//?/")
        || text.starts_with("//./")
    {
        return true;
    }

    RegexSet::backslash_unc().is_match(text)
        || RegexSet::forward_slash_unc().is_match(text)
        || RegexSet::mixed_slash_unc().is_match(text)
        || RegexSet::reverse_mixed_slash_unc().is_match(text)
        || RegexSet::webdav_ssl_port().is_match(text)
        || text.to_ascii_lowercase().contains("davwwwroot")
        || RegexSet::ipv4_unc().is_match(text)
        || RegexSet::ipv6_unc().is_match(text)
}

/// 对用户路径做执行前预校验。
///
/// `path` 是原始输入路径；`operation` 是文件操作类型；`home_dir` 用于展开安全 `~`。
/// 返回值只表达无需文件系统访问的安全判断；后续仍需调用 `PathGuard` 做根目录校验。
pub fn precheck_path(path: &str, operation: FileOperationType, home_dir: &Path) -> PathPrecheck {
    let unquoted = path.trim().trim_matches(['\'', '"']);
    let clean_path = expand_tilde(unquoted, home_dir);

    if contains_vulnerable_unc_path(&clean_path) {
        return denied(clean_path, "UNC network paths require manual approval");
    }
    if clean_path.starts_with('~') {
        return denied(
            clean_path,
            "Tilde expansion variants (~user, ~+, ~-) in paths require manual approval",
        );
    }
    if contains_shell_expansion(&clean_path) {
        return denied(
            clean_path,
            "Shell expansion syntax in paths requires manual approval",
        );
    }
    if contains_glob_pattern(&clean_path)
        && matches!(
            operation,
            FileOperationType::Write | FileOperationType::Create
        )
    {
        return denied(
            clean_path,
            "Glob patterns are not allowed in write operations. Please specify an exact file path.",
        );
    }

    PathPrecheck {
        allowed: true,
        clean_path,
        reason: None,
    }
}

/// 判断删除目标是否危险。
///
/// `resolved_path` 是已经解析过的路径文本。函数对齐旧 TS 的根目录、home、驱动器根、
/// 根目录直接子级和通配删除判断。
pub fn is_dangerous_removal_path(resolved_path: &str, home_dir: &Path) -> bool {
    let forward_slashed = collapse_separators(resolved_path);
    if forward_slashed == "*" || forward_slashed.ends_with("/*") {
        return true;
    }

    let normalized = if forward_slashed == "/" {
        forward_slashed
    } else {
        forward_slashed.trim_end_matches('/').to_string()
    };

    if normalized == "/" || is_windows_drive_root(&normalized) {
        return true;
    }

    let normalized_home = collapse_separators(&home_dir.to_string_lossy());
    if normalized == normalized_home {
        return true;
    }

    let path = PathBuf::from(&normalized);
    if path.parent().is_some_and(|parent| parent == Path::new("/")) {
        return true;
    }

    is_windows_drive_child(&normalized)
}

/// 构造拒绝预校验结果。
///
/// `clean_path` 是清理后的路径；`reason` 是用户可见拒绝原因。
fn denied(clean_path: String, reason: &str) -> PathPrecheck {
    PathPrecheck {
        allowed: false,
        clean_path,
        reason: Some(reason.to_string()),
    }
}

/// 折叠路径分隔符为 `/`。
///
/// `path` 是任意平台路径文本；返回值用于文本级危险路径判断。
fn collapse_separators(path: &str) -> String {
    let mut output = String::new();
    let mut previous_was_separator = false;
    for ch in path.chars() {
        let is_separator = ch == '/' || ch == '\\';
        if is_separator {
            if !previous_was_separator {
                output.push('/');
            }
            previous_was_separator = true;
        } else {
            output.push(ch);
            previous_was_separator = false;
        }
    }
    output
}

/// 判断 Windows 驱动器根目录。
///
/// `path` 是已经 `/` 化的路径文本；返回值覆盖 `C:` 和 `C:/`。
fn is_windows_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()
        || bytes.len() == 3
            && bytes[1] == b':'
            && bytes[2] == b'/'
            && bytes[0].is_ascii_alphabetic()
}

/// 判断 Windows 驱动器直接子级。
///
/// `path` 是已经 `/` 化的路径文本；返回值覆盖 `C:/Windows`、`D:/Users` 等。
fn is_windows_drive_child(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 5 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'/' {
        return false;
    }
    !path[3..].contains('/')
}

struct RegexSet;

impl RegexSet {
    fn backslash_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"(?i)\\\\[^\s\\/]+(?:@(?:\d+|ssl))?(?:[\\/]|$|\s)")
                .expect("backslash UNC regex must compile")
        })
    }

    fn forward_slash_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"(?i)(^|[^:])//[^\s\\/]+(?:@(?:\d+|ssl))?(?:[\\/]|$|\s)")
                .expect("forward slash UNC regex must compile")
        })
    }

    fn mixed_slash_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"/\\{2,}[^\s\\/]").expect("mixed slash UNC regex must compile")
        })
    }

    fn reverse_mixed_slash_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"\\{2,}/[^\s\\/]")
                .expect("reverse mixed slash UNC regex must compile")
        })
    }

    fn webdav_ssl_port() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"(?i)(@SSL@\d+|@\d+@SSL)").expect("WebDAV SSL regex must compile")
        })
    }

    fn ipv4_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"^(\\\\|//)(\d{1,3}\.){3}\d{1,3}[\\/]")
                .expect("IPv4 UNC regex must compile")
        })
    }

    fn ipv6_unc() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"^(\\\\|//)\[[\da-fA-F:]+\][\\/]")
                .expect("IPv6 UNC regex must compile")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验目录列表最多展示 5 项。
    #[test]
    fn formats_directory_list_like_ts() {
        let dirs = (0..7).map(|index| format!("d{index}")).collect::<Vec<_>>();
        assert_eq!(
            format_directory_list(&dirs),
            "'d0', 'd1', 'd2', 'd3', 'd4', and 2 more"
        );
    }

    /// 校验 glob base 提取。
    #[test]
    fn extracts_glob_base_directory() {
        assert_eq!(glob_base_directory("/path/to/*.txt"), "/path/to");
        assert_eq!(glob_base_directory("*.rs"), ".");
        assert_eq!(glob_base_directory("/**/*.rs"), "/");
    }

    /// 校验路径预校验拒绝 shell expansion。
    #[test]
    fn precheck_rejects_shell_expansion() {
        let home = Path::new("/home/me");
        let result = precheck_path("$HOME/file", FileOperationType::Read, home);
        assert!(!result.allowed);
        assert!(result.reason.unwrap().contains("Shell expansion"));
    }

    /// 校验写入 glob 被拒绝但读取 glob 允许继续。
    #[test]
    fn precheck_rejects_write_glob_only() {
        let home = Path::new("/home/me");
        assert!(!precheck_path("*.rs", FileOperationType::Write, home).allowed);
        assert!(precheck_path("*.rs", FileOperationType::Read, home).allowed);
    }

    /// 校验危险删除路径。
    #[test]
    fn detects_dangerous_removal_paths() {
        let home = Path::new("/home/me");
        assert!(is_dangerous_removal_path("/", home));
        assert!(is_dangerous_removal_path("/usr", home));
        assert!(is_dangerous_removal_path("/tmp/*", home));
        assert!(is_dangerous_removal_path("C:\\Windows", home));
        assert!(!is_dangerous_removal_path("/work/project/file", home));
    }

    /// 校验 UNC 路径检测。
    #[test]
    fn detects_unc_paths() {
        assert!(contains_vulnerable_unc_path(r"\\server\share\file"));
        assert!(contains_vulnerable_unc_path("//server/share/file"));
        assert!(contains_vulnerable_unc_path(r"/\\server\share"));
        assert!(contains_vulnerable_unc_path(r"\\/server/share"));
        assert!(contains_vulnerable_unc_path(r"\\server@SSL@8443\share"));
        assert!(contains_vulnerable_unc_path(r"\\server\DavWWWRoot\file"));
        assert!(contains_vulnerable_unc_path(r"\\192.168.1.1\share"));
        assert!(contains_vulnerable_unc_path(r"\\[2001:db8::1]\share"));
        assert!(
            precheck_path(
                r"\\?\C:\repo\file",
                FileOperationType::Read,
                Path::new("/home/me")
            )
            .reason
            .unwrap()
            .contains("UNC network")
        );
        assert!(!contains_vulnerable_unc_path("https://example.com/path"));
    }
}
