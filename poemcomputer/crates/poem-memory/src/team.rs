use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Team memory 启用设置。
///
/// TS `isTeamMemoryEnabled()` 同时要求 auto memory 已启用，并且 GrowthBook
/// `tengu_herring_clock` 特性开启。Rust 侧把这两个输入显式化，避免读取全局缓存。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeamMemorySettings {
    /// auto memory 是否启用。
    pub auto_memory_enabled: bool,
    /// team memory 特性开关是否启用。
    pub team_memory_feature_enabled: bool,
}

impl TeamMemorySettings {
    /// 判断 team memory 是否可用。
    pub fn is_enabled(self) -> bool {
        self.auto_memory_enabled && self.team_memory_feature_enabled
    }
}

/// Team memory 路径错误。
#[derive(Debug)]
pub enum TeamPathError {
    /// 输入包含路径穿越、注入或符号链接逃逸。
    Traversal {
        /// 错误原因。
        reason: String,
    },
    /// 读取文件系统状态失败。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层 IO 错误。
        source: io::Error,
    },
}

impl TeamPathError {
    /// 创建路径穿越错误。
    fn traversal(reason: impl Into<String>) -> Self {
        Self::Traversal {
            reason: reason.into(),
        }
    }

    /// 创建 IO 错误。
    fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-memory team 路径子范围 0xP000B111–0xP000B112。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Traversal { .. } => "0xP000B111",
            Self::Io { .. } => "0xP000B112",
        }
    }
}

impl Display for TeamPathError {
    /// 输出稳定错误文案。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            TeamPathError::Traversal { reason } => write!(formatter, "[{code}] {reason}"),
            TeamPathError::Io { context, source } => {
                write!(formatter, "[{code}] {context}: {source}")
            }
        }
    }
}

impl Error for TeamPathError {
    /// 返回底层错误。
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            TeamPathError::Io { source, .. } => Some(source),
            TeamPathError::Traversal { .. } => None,
        }
    }
}

/// Team memory 路径解析器。
///
/// TS `getTeamMemPath()` 将 team memory 放在 auto-memory 目录的 `team/`
/// 子目录中。Rust 侧由调用方传入已经计算好的 auto-memory 路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPaths {
    /// auto-memory 根目录。
    auto_memory_root: PathBuf,
    /// 显式 team memory 根目录。
    team_dir_override: Option<PathBuf>,
}

impl TeamMemoryPaths {
    /// 创建路径解析器。
    pub fn new(auto_memory_root: impl Into<PathBuf>) -> Self {
        Self {
            auto_memory_root: auto_memory_root.into(),
            team_dir_override: None,
        }
    }

    /// 从已经计算好的 team memory 根目录创建路径解析器。
    ///
    /// TS `teamMemorySync` 内部经常直接持有 `getTeamMemPath()` 的结果；Rust 服务层
    /// 迁移时也会传入已解析的 team 根目录，因此不能再额外追加 `team/`。
    pub fn from_team_dir(team_dir: impl Into<PathBuf>) -> Self {
        let team_dir = team_dir.into();
        let auto_memory_root = team_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            auto_memory_root,
            team_dir_override: Some(team_dir),
        }
    }

    /// 返回 auto-memory 根目录。
    pub fn auto_memory_root(&self) -> &Path {
        &self.auto_memory_root
    }

    /// 返回 team memory 根目录。
    pub fn team_dir(&self) -> PathBuf {
        self.team_dir_override
            .clone()
            .unwrap_or_else(|| self.auto_memory_root.join("team"))
    }

    /// 返回 team memory 入口文件。
    pub fn entrypoint(&self) -> PathBuf {
        self.team_dir().join("MEMORY.md")
    }

    /// 判断文件路径是否位于 team memory 目录下。
    ///
    /// 对齐 TS `isTeamMemPath()` 的字符串级 containment：先绝对化并规范化
    /// `..` 片段，但不解析符号链接。写入路径必须使用 `validate_write_path()`。
    pub fn is_team_path(&self, file_path: impl AsRef<Path>) -> bool {
        let Ok(candidate) = absolute_normalized(file_path.as_ref()) else {
            return false;
        };
        let Ok(team_dir) = absolute_normalized(&self.team_dir()) else {
            return false;
        };
        path_starts_with_directory(&candidate, &team_dir)
    }

    /// 判断文件路径是否是启用状态下的 team memory 文件。
    pub fn is_team_file(&self, file_path: impl AsRef<Path>, settings: TeamMemorySettings) -> bool {
        settings.is_enabled() && self.is_team_path(file_path)
    }

    /// 校验即将写入的绝对或相对路径是否仍位于 team memory 目录内。
    ///
    /// 对齐 TS `validateTeamMemWritePath()`：先做字符串级 containment，再解析最深
    /// 已存在祖先的 symlink，防止通过目录内符号链接写到目录外。
    pub fn validate_write_path(
        &self,
        file_path: impl AsRef<Path>,
    ) -> Result<PathBuf, TeamPathError> {
        let file_path = file_path.as_ref();
        let file_text = file_path.to_string_lossy();
        if file_text.contains('\0') {
            return Err(TeamPathError::traversal(format!(
                "Null byte in path: \"{file_text}\""
            )));
        }

        let resolved_path = absolute_normalized(file_path).map_err(|error| {
            TeamPathError::io(
                format!("Cannot normalize team memory path \"{file_text}\""),
                error,
            )
        })?;
        let team_dir = absolute_normalized(&self.team_dir())
            .map_err(|error| TeamPathError::io("Cannot normalize team memory directory", error))?;
        if !path_starts_with_directory(&resolved_path, &team_dir) {
            return Err(TeamPathError::traversal(format!(
                "Path escapes team memory directory: \"{file_text}\""
            )));
        }

        let real_path = realpath_deepest_existing(&resolved_path)?;
        if !self.is_real_path_within_team_dir(&real_path)? {
            return Err(TeamPathError::traversal(format!(
                "Path escapes team memory directory via symlink: \"{file_text}\""
            )));
        }

        Ok(resolved_path)
    }

    /// 校验来自服务端或本地枚举的相对 key，并返回可写入的绝对路径。
    pub fn validate_key(&self, relative_key: &str) -> Result<PathBuf, TeamPathError> {
        sanitize_path_key(relative_key)?;
        let full_path = self.team_dir().join(relative_key);
        let resolved_path = absolute_normalized(&full_path).map_err(|error| {
            TeamPathError::io(
                format!("Cannot normalize team memory key \"{relative_key}\""),
                error,
            )
        })?;
        let team_dir = absolute_normalized(&self.team_dir())
            .map_err(|error| TeamPathError::io("Cannot normalize team memory directory", error))?;
        if !path_starts_with_directory(&resolved_path, &team_dir) {
            return Err(TeamPathError::traversal(format!(
                "Key escapes team memory directory: \"{relative_key}\""
            )));
        }

        let real_path = realpath_deepest_existing(&resolved_path)?;
        if !self.is_real_path_within_team_dir(&real_path)? {
            return Err(TeamPathError::traversal(format!(
                "Key escapes team memory directory via symlink: \"{relative_key}\""
            )));
        }

        Ok(resolved_path)
    }

    /// 使用 realpath 级 containment 判断真实路径是否仍在 team memory 目录内。
    fn is_real_path_within_team_dir(&self, real_candidate: &Path) -> Result<bool, TeamPathError> {
        let team_dir = self.team_dir();
        let real_team_dir = match fs::canonicalize(&team_dir) {
            Ok(path) => path,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(true);
            }
            Err(error) => {
                return Err(TeamPathError::io(
                    format!(
                        "Cannot verify team memory directory \"{}\"",
                        team_dir.display()
                    ),
                    error,
                ));
            }
        };
        Ok(path_starts_with_directory(real_candidate, &real_team_dir))
    }
}

/// 清理服务端 key 中的危险路径片段。
fn sanitize_path_key(key: &str) -> Result<(), TeamPathError> {
    if key.contains('\0') {
        return Err(TeamPathError::traversal(format!(
            "Null byte in path key: \"{key}\""
        )));
    }
    if percent_decoded_contains_traversal(key) {
        return Err(TeamPathError::traversal(format!(
            "URL-encoded traversal in path key: \"{key}\""
        )));
    }
    if contains_nfkc_traversal_equivalent(key) {
        return Err(TeamPathError::traversal(format!(
            "Unicode-normalized traversal in path key: \"{key}\""
        )));
    }
    if key.contains('\\') {
        return Err(TeamPathError::traversal(format!(
            "Backslash in path key: \"{key}\""
        )));
    }
    let path = Path::new(key);
    if path.is_absolute() {
        return Err(TeamPathError::traversal(format!(
            "Absolute path key: \"{key}\""
        )));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(TeamPathError::traversal(format!(
            "Parent segment in path key: \"{key}\""
        )));
    }
    Ok(())
}

/// 判断百分号解码后是否暴露穿越或路径分隔符。
fn percent_decoded_contains_traversal(key: &str) -> bool {
    let Some(decoded) = percent_decode(key) else {
        return false;
    };
    decoded != key && (decoded.contains("..") || decoded.contains('/') || decoded.contains('\\'))
}

/// 执行最小 URL percent decode。
fn percent_decode(input: &str) -> Option<String> {
    if !input.as_bytes().contains(&b'%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            output.push((high << 4) | low);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

/// 将十六进制字节转为数值。
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 检查 NFKC 常见全角路径穿越等价字符。
fn contains_nfkc_traversal_equivalent(key: &str) -> bool {
    let mut normalized = String::with_capacity(key.len());
    for character in key.chars() {
        match character {
            '\u{ff0e}' => normalized.push('.'),
            '\u{ff0f}' => normalized.push('/'),
            '\u{ff3c}' => normalized.push('\\'),
            _ => normalized.push(character),
        }
    }
    normalized != key
        && (normalized.contains("..")
            || normalized.contains('/')
            || normalized.contains('\\')
            || normalized.contains('\0'))
}

/// 绝对化并规范化路径中的 `.` 和 `..` 片段。
fn absolute_normalized(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(normalize_path(&absolute))
}

/// 不访问文件系统地规范化路径。
fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

/// 判断 candidate 是否等于目录或位于目录下。
fn path_starts_with_directory(candidate: &Path, directory: &Path) -> bool {
    candidate == directory || candidate.starts_with(directory)
}

/// 解析最深的已存在祖先，并把不存在的尾部重新拼回。
fn realpath_deepest_existing(absolute_path: &Path) -> Result<PathBuf, TeamPathError> {
    let mut tail = Vec::new();
    let mut current = absolute_path.to_path_buf();

    loop {
        match fs::canonicalize(&current) {
            Ok(real_current) => {
                let mut result = real_current;
                for part in tail.iter().rev() {
                    result.push(part);
                }
                return Ok(result);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if let Ok(metadata) = fs::symlink_metadata(&current)
                    && metadata.file_type().is_symlink()
                {
                    return Err(TeamPathError::traversal(format!(
                        "Dangling symlink detected (target does not exist): \"{}\"",
                        current.display()
                    )));
                }
                let Some(file_name) = current.file_name().map(|name| name.to_os_string()) else {
                    return Ok(absolute_path.to_path_buf());
                };
                tail.push(file_name);
                if !current.pop() {
                    return Ok(absolute_path.to_path_buf());
                }
            }
            Err(error) => {
                return match error.kind() {
                    io::ErrorKind::NotADirectory => {
                        let Some(file_name) = current.file_name().map(|name| name.to_os_string())
                        else {
                            return Ok(absolute_path.to_path_buf());
                        };
                        tail.push(file_name);
                        if current.pop() {
                            continue;
                        }
                        Ok(absolute_path.to_path_buf())
                    }
                    _ => Err(TeamPathError::io(
                        format!("Cannot verify path containment \"{}\"", current.display()),
                        error,
                    )),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn team_memory_enabled_requires_auto_memory_and_feature_gate() {
        assert!(
            TeamMemorySettings {
                auto_memory_enabled: true,
                team_memory_feature_enabled: true,
            }
            .is_enabled()
        );
        assert!(
            !TeamMemorySettings {
                auto_memory_enabled: false,
                team_memory_feature_enabled: true,
            }
            .is_enabled()
        );
        assert!(
            !TeamMemorySettings {
                auto_memory_enabled: true,
                team_memory_feature_enabled: false,
            }
            .is_enabled()
        );
    }

    #[test]
    fn team_paths_match_ts_team_subdirectory_and_entrypoint() {
        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));

        assert_eq!(paths.team_dir(), root.path().join("memory").join("team"));
        assert_eq!(
            paths.entrypoint(),
            root.path().join("memory").join("team").join("MEMORY.md")
        );
    }

    #[test]
    fn team_paths_can_wrap_existing_team_directory_without_appending_team_again() {
        let root = tempdir().unwrap();
        let team_dir = root.path().join("memory").join("team");
        let paths = TeamMemoryPaths::from_team_dir(&team_dir);

        assert_eq!(paths.team_dir(), team_dir);
        assert_eq!(
            paths.entrypoint(),
            root.path().join("memory").join("team").join("MEMORY.md")
        );
    }

    #[test]
    fn team_path_detection_requires_enabled_settings_for_team_file() {
        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));
        let team_file = paths.team_dir().join("MEMORY.md");
        let sibling = root.path().join("memory-team").join("MEMORY.md");

        assert!(paths.is_team_path(&team_file));
        assert!(!paths.is_team_path(&sibling));
        assert!(paths.is_team_file(
            &team_file,
            TeamMemorySettings {
                auto_memory_enabled: true,
                team_memory_feature_enabled: true,
            }
        ));
        assert!(!paths.is_team_file(
            &team_file,
            TeamMemorySettings {
                auto_memory_enabled: false,
                team_memory_feature_enabled: true,
            }
        ));
    }

    #[test]
    fn validate_key_rejects_traversal_and_injection_vectors() {
        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));

        for key in [
            "../outside.md",
            "/absolute.md",
            "nested\\windows.md",
            "%2e%2e%2fsecret.md",
            "%ZZ.md",
            "safe\0name.md",
            "\u{ff0e}\u{ff0e}\u{ff0f}secret.md",
        ] {
            let accepted_malformed_percent = key == "%ZZ.md";
            let result = paths.validate_key(key);
            if accepted_malformed_percent {
                assert!(
                    result.is_ok(),
                    "malformed percent encoding should match TS leniency"
                );
            } else {
                assert!(result.is_err(), "{key} should be rejected");
            }
        }

        let valid = paths.validate_key("nested/MEMORY.md").unwrap();
        assert!(valid.ends_with(Path::new("nested").join("MEMORY.md")));
    }

    #[test]
    fn validate_write_path_rejects_prefix_attack_and_accepts_nested_path() {
        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));
        fs::create_dir_all(paths.team_dir()).unwrap();

        let valid = paths
            .validate_write_path(paths.team_dir().join("nested").join("MEMORY.md"))
            .unwrap();
        assert!(valid.ends_with(Path::new("nested").join("MEMORY.md")));

        let sibling = root.path().join("memory-team").join("MEMORY.md");
        assert!(paths.validate_write_path(sibling).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn validate_write_path_rejects_symlink_escape_on_unix() {
        use std::os::unix::fs::symlink;

        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));
        fs::create_dir_all(paths.team_dir()).unwrap();
        let outside = root.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, paths.team_dir().join("link")).unwrap();

        let escaped = paths.team_dir().join("link").join("MEMORY.md");
        assert!(paths.validate_write_path(escaped).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn validate_write_path_rejects_symlink_escape_on_windows() {
        use std::os::windows::fs::symlink_dir;

        let root = tempdir().unwrap();
        let paths = TeamMemoryPaths::new(root.path().join("memory"));
        fs::create_dir_all(paths.team_dir()).unwrap();
        let outside = root.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        if symlink_dir(&outside, paths.team_dir().join("link")).is_err() {
            return;
        }

        let escaped = paths.team_dir().join("link").join("MEMORY.md");
        assert!(paths.validate_write_path(escaped).is_err());
    }
}
