use crate::MemoryError;
use poem_i18n::t;
use poem_permission::PathGuard;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

const MAX_MEMORY_FILES: usize = 200;
const FRONTMATTER_MAX_LINES: usize = 30;

/// Auto-memory frontmatter 类型。
///
/// 对齐 TS `memdir/memoryTypes.ts`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryType {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryType {
    /// 解析原始 frontmatter `type` 值。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "user" => Some(Self::User),
            "feedback" => Some(Self::Feedback),
            "project" => Some(Self::Project),
            "reference" => Some(Self::Reference),
            _ => None,
        }
    }

    /// 返回稳定的 manifest 标签文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Feedback => "feedback",
            Self::Project => "project",
            Self::Reference => "reference",
        }
    }
}

/// auto-memory 目录下记忆文件的头部元数据。
///
/// 是 TS `MemoryHeader`（`memdir/memoryScan.ts`）的 Rust 等价物。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryHeader {
    pub filename: String,
    pub file_path: PathBuf,
    pub mtime_ms: u64,
    pub description: Option<String>,
    pub memory_type: Option<MemoryType>,
}

/// auto-memory 目录 manifest 的扫描器。
#[derive(Debug, Clone)]
pub struct MemdirScanner {
    guard: PathGuard,
}

impl MemdirScanner {
    /// 创建受指定路径守卫约束的扫描器。
    pub fn new(guard: PathGuard) -> Self {
        Self { guard }
    }

    /// 扫描 Markdown 记忆文件，按最新在前返回 header，上限 200 条。
    ///
    /// 对齐 TS `scanMemoryFiles`：递归列出 `.md`、排除 `MEMORY.md`、
    /// 只读前 30 行、解析 `description` 和 `type`、按 mtime 降序排序，
    /// 并静默跳过无法读取的文件。
    pub fn scan_headers(
        &self,
        memory_dir: impl Into<PathBuf>,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<Vec<MemoryHeader>, MemoryError> {
        if cancelled {
            return Err(MemoryError::Cancelled);
        }
        let started_at = Instant::now();
        let memory_dir = self.guard.guard(memory_dir.into())?.normalized;
        let mut headers = Vec::new();
        visit_memory_files(&memory_dir, &mut |path| {
            if started_at.elapsed() > timeout {
                return;
            }
            let Some(header) = read_memory_header(&memory_dir, path) else {
                return;
            };
            headers.push(header);
        })
        .map_err(|source| MemoryError::Io {
            context: t("memory.scanAutoDirFailed"),
            source,
        })?;
        if started_at.elapsed() > timeout {
            return Err(MemoryError::TimedOut);
        }
        headers.sort_by(|left, right| {
            right
                .mtime_ms
                .cmp(&left.mtime_ms)
                .then_with(|| left.filename.cmp(&right.filename))
        });
        headers.truncate(MAX_MEMORY_FILES);
        Ok(headers)
    }
}

/// 将记忆 header 格式化为 recall/extraction 提示词所用的 manifest 文本。
pub fn format_memory_manifest(memories: &[MemoryHeader]) -> String {
    memories
        .iter()
        .map(|memory| {
            let tag = memory
                .memory_type
                .map(|memory_type| format!("[{}] ", memory_type.as_str()))
                .unwrap_or_default();
            let timestamp = iso8601_utc_from_millis(memory.mtime_ms);
            match &memory.description {
                Some(description) if !description.is_empty() => {
                    format!("- {tag}{} ({timestamp}): {description}", memory.filename)
                }
                _ => format!("- {tag}{} ({timestamp})", memory.filename),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn visit_memory_files(root: &Path, visitor: &mut dyn FnMut(&Path)) -> std::io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            visit_memory_files(&path, visitor)?;
        } else if is_memdir_markdown_file(&path) {
            visitor(&path);
        }
    }
    Ok(())
}

fn is_memdir_markdown_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.ends_with(".md") && name != "MEMORY.md"
}

fn read_memory_header(memory_dir: &Path, path: &Path) -> Option<MemoryHeader> {
    let metadata = fs::metadata(path).ok()?;
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let content = read_first_lines(path, FRONTMATTER_MAX_LINES).ok()?;
    let frontmatter = parse_memory_frontmatter(&content);
    Some(MemoryHeader {
        filename: path
            .strip_prefix(memory_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/"),
        file_path: path.to_path_buf(),
        mtime_ms,
        description: frontmatter.description,
        memory_type: frontmatter.memory_type,
    })
}

fn read_first_lines(path: &Path, max_lines: usize) -> std::io::Result<String> {
    let content = fs::read_to_string(path)?;
    Ok(content
        .lines()
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n"))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedMemoryFrontmatter {
    description: Option<String>,
    memory_type: Option<MemoryType>,
}

fn parse_memory_frontmatter(markdown: &str) -> ParsedMemoryFrontmatter {
    let Some(rest) = markdown.strip_prefix("---\n") else {
        return ParsedMemoryFrontmatter::default();
    };
    let Some(end) = rest.find("\n---") else {
        return ParsedMemoryFrontmatter::default();
    };
    let frontmatter = &rest[..end];
    let mut parsed = ParsedMemoryFrontmatter::default();
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = normalize_frontmatter_scalar(value);
        match key.trim() {
            "description" if !value.is_empty() => parsed.description = Some(value),
            "type" => parsed.memory_type = MemoryType::parse(&value),
            _ => {}
        }
    }
    parsed
}

fn normalize_frontmatter_scalar(value: &str) -> String {
    let value = value.trim();
    if value.eq_ignore_ascii_case("null") {
        return String::new();
    }
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn iso8601_utc_from_millis(millis: u64) -> String {
    let system_time = UNIX_EPOCH + Duration::from_millis(millis);
    let seconds = system_time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let millis = millis % 1000;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096).div_euclid(365);
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2).div_euclid(153);
    let day = doy - (153 * mp + 2).div_euclid(5) + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_permission::PathGuard;
    use std::fs;
    use std::thread;
    use tempfile::tempdir;

    #[test]
    fn parses_memory_frontmatter_like_ts_manifest_scan() {
        let parsed = parse_memory_frontmatter(
            "---\ndescription: \"Use GraphQL: v2\"\ntype: feedback\n---\nbody\n",
        );

        assert_eq!(
            parsed,
            ParsedMemoryFrontmatter {
                description: Some("Use GraphQL: v2".to_string()),
                memory_type: Some(MemoryType::Feedback),
            }
        );

        let invalid = parse_memory_frontmatter("---\ndescription: null\ntype: code\n---\nbody\n");
        assert_eq!(invalid.description, None);
        assert_eq!(invalid.memory_type, None);
    }

    #[test]
    fn scans_md_headers_excluding_memory_md_sorted_newest_first() {
        let temp = tempdir().unwrap();
        let memory_dir = temp.path();
        fs::write(memory_dir.join("MEMORY.md"), "index\n").unwrap();
        fs::write(
            memory_dir.join("older.md"),
            "---\ndescription: Old note\ntype: user\n---\nbody\n",
        )
        .unwrap();
        thread::sleep(Duration::from_millis(25));
        fs::create_dir_all(memory_dir.join("nested")).unwrap();
        fs::write(
            memory_dir.join("nested").join("newer.md"),
            "---\ndescription: New note\ntype: project\n---\nbody\n",
        )
        .unwrap();
        fs::write(memory_dir.join("nested").join("ignored.txt"), "no\n").unwrap();

        let scanner = MemdirScanner::new(PathGuard::new([memory_dir.to_path_buf()]).unwrap());
        let headers = scanner
            .scan_headers(memory_dir, false, Duration::from_secs(2))
            .unwrap();

        assert_eq!(
            headers
                .iter()
                .map(|header| (
                    header.filename.as_str(),
                    header.description.as_deref(),
                    header.memory_type,
                ))
                .collect::<Vec<_>>(),
            vec![
                (
                    "nested/newer.md",
                    Some("New note"),
                    Some(MemoryType::Project)
                ),
                ("older.md", Some("Old note"), Some(MemoryType::User)),
            ]
        );
    }

    #[test]
    fn formats_memory_manifest_with_type_description_and_iso_timestamp() {
        let manifest = format_memory_manifest(&[
            MemoryHeader {
                filename: "nested/newer.md".to_string(),
                file_path: PathBuf::from("nested/newer.md"),
                mtime_ms: 1_704_067_200_123,
                description: Some("New note".to_string()),
                memory_type: Some(MemoryType::Project),
            },
            MemoryHeader {
                filename: "plain.md".to_string(),
                file_path: PathBuf::from("plain.md"),
                mtime_ms: 0,
                description: None,
                memory_type: None,
            },
        ]);

        assert_eq!(
            manifest,
            "- [project] nested/newer.md (2024-01-01T00:00:00.123Z): New note\n- plain.md (1970-01-01T00:00:00.000Z)"
        );
    }

    #[test]
    fn scan_headers_caps_to_legacy_two_hundred_files() {
        let temp = tempdir().unwrap();
        let memory_dir = temp.path();
        for index in 0..205 {
            fs::write(
                memory_dir.join(format!("memory-{index:03}.md")),
                format!("---\ndescription: note {index}\ntype: reference\n---\n"),
            )
            .unwrap();
        }

        let scanner = MemdirScanner::new(PathGuard::new([memory_dir.to_path_buf()]).unwrap());
        let headers = scanner
            .scan_headers(memory_dir, false, Duration::from_secs(2))
            .unwrap();

        assert_eq!(headers.len(), MAX_MEMORY_FILES);
    }

    #[test]
    fn civil_date_conversion_covers_unix_epoch_and_leap_day() {
        assert_eq!(iso8601_utc_from_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso8601_utc_from_millis(1_709_251_200_000),
            "2024-03-01T00:00:00.000Z"
        );
    }
}
