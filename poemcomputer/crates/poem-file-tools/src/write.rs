//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：write.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::FileToolError;
use crate::internal_permission::{FileToolInternalPathContext, guard_editable_path};
use crate::secret_guard::TeamMemorySecretGuard;
use poem_i18n::t;
use poem_permission::PathGuard;
use poem_session::{atomic_write_bytes, atomic_write_text};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// 写入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// 覆盖写入。
    Overwrite,
    /// 追加写入。
    Append,
    /// 仅当文件不存在时写入。
    CreateNew,
}

/// 文件写入请求。
///
/// 请求包含目标路径和完整文本内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWriteRequest {
    /// 目标路径。
    pub path: PathBuf,
    /// 写入内容。
    pub content: String,
    /// 写入模式。
    pub mode: WriteMode,
    /// 是否创建备份。
    pub backup: bool,
    /// 预期的文件内容（用于防过时检查）。
    ///
    /// 如果提供，写入前会检查文件当前内容是否匹配。不匹配时返回错误，
    /// 防止覆盖已被其他进程修改的文件。
    pub expected_content: Option<String>,
}

impl FileWriteRequest {
    /// 创建覆盖写入请求。
    pub fn overwrite(path: PathBuf, content: String) -> Self {
        Self {
            path,
            content,
            mode: WriteMode::Overwrite,
            backup: false,
            expected_content: None,
        }
    }

    /// 创建追加写入请求。
    pub fn append(path: PathBuf, content: String) -> Self {
        Self {
            path,
            content,
            mode: WriteMode::Append,
            backup: false,
            expected_content: None,
        }
    }

    /// 设置备份。
    pub fn with_backup(mut self) -> Self {
        self.backup = true;
        self
    }

    /// 设置预期内容（防过时检查）。
    ///
    /// 写入前会检查文件当前内容是否匹配预期内容。不匹配时返回错误。
    pub fn with_expected_content(mut self, expected: String) -> Self {
        self.expected_content = Some(expected);
        self
    }
}

/// 写入结果。
#[derive(Debug, Clone)]
pub struct WriteResult {
    /// 规范化路径。
    pub path: PathBuf,
    /// 写入字节数。
    pub bytes_written: usize,
    /// 备份路径（如果有）。
    pub backup_path: Option<PathBuf>,
}

/// 文件写入工具。
///
/// 工具使用路径守卫限制写入范围，并通过原子写入替换目标文件。
#[derive(Debug, Clone)]
pub struct FileWriteTool {
    /// 路径守卫。
    guard: PathGuard,
    /// 团队记忆 secret 防护。
    team_memory_secret_guard: TeamMemorySecretGuard,
    /// 显式注入的 TS internal editable path carve-out 上下文。
    internal_path_context: Option<FileToolInternalPathContext>,
}

impl FileWriteTool {
    /// 创建文件写入工具。
    ///
    /// `guard` 是路径守卫；返回值不创建文件。
    pub fn new(guard: PathGuard) -> Self {
        Self {
            guard,
            team_memory_secret_guard: TeamMemorySecretGuard::disabled(),
            internal_path_context: None,
        }
    }

    /// 配置团队记忆根目录。
    ///
    /// `root` 是团队记忆目录；启用后写入该目录的内容会先按 TS team memory secret guard 规则扫描。
    pub fn with_team_memory_root(mut self, root: impl AsRef<Path>) -> Self {
        self.team_memory_secret_guard = TeamMemorySecretGuard::with_root(root.as_ref());
        self
    }

    /// 配置 internal editable path carve-out 上下文。
    ///
    /// 未配置时保持原 PathGuard-only 行为；配置后仅当普通 guard 拒绝且
    /// `check_editable_internal_path_with_context` 明确允许时，才按 TS 内部路径规则继续写入。
    pub fn with_internal_path_context(mut self, context: FileToolInternalPathContext) -> Self {
        self.internal_path_context = Some(context);
        self
    }

    /// 使用新的路径守卫复用当前写入保护配置。
    ///
    /// `guard` 是调用方为已授权路径构造的临时守卫；团队记忆 secret guard 等保护保持不变。
    pub fn with_guard(&self, guard: PathGuard) -> Self {
        Self {
            guard,
            team_memory_secret_guard: self.team_memory_secret_guard.clone(),
            internal_path_context: self.internal_path_context.clone(),
        }
    }

    /// 执行写入。
    ///
    /// `request` 是写入请求；返回值是写入结果。
    /// 如果设置了 `expected_content`，写入前会检查文件当前内容是否匹配。
    pub fn write(&self, request: FileWriteRequest) -> Result<WriteResult, FileToolError> {
        let guarded = guard_editable_path(
            &self.guard,
            self.internal_path_context.as_ref(),
            &request.path,
        )?;
        let path = &guarded.normalized;

        // 检查 CreateNew 模式
        if request.mode == WriteMode::CreateNew && path.exists() {
            return Err(FileToolError::Io {
                context: t("fileTools.fileAlreadyExists"),
                source: std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    t("fileTools.fileAlreadyExists"),
                ),
            });
        }

        let existing_encoding = detect_existing_write_encoding(&guarded);

        // 防过时检查
        if let Some(ref expected) = request.expected_content
            && path.exists()
        {
            let current =
                read_existing_text_for_write(&guarded).map_err(|e| FileToolError::Io {
                    context: t("fileTools.readForStalenessCheckFailed"),
                    source: e,
                })?;
            if &current != expected {
                return Err(FileToolError::Io {
                    context: t("fileTools.fileStaleCheckFailed"),
                    source: std::io::Error::other(t("fileTools.fileStaleModified")),
                });
            }
        }

        // 创建备份
        let backup_path = if request.backup && path.exists() {
            let backup = path.with_extension(format!(
                "{}.bak",
                path.extension().unwrap_or_default().to_string_lossy()
            ));
            let bytes = guarded.read_bytes().map_err(|e| FileToolError::Io {
                context: t("fileTools.createBackupFailed"),
                source: e,
            })?;
            atomic_write_bytes(&backup, &bytes).map_err(FileToolError::from)?;

            Some(backup)
        } else {
            None
        };

        match request.mode {
            WriteMode::Overwrite | WriteMode::CreateNew => {
                self.team_memory_secret_guard
                    .validate_write(path, &request.content)?;
                write_text_preserving_existing_encoding(path, &request.content, existing_encoding)?;
            }
            WriteMode::Append => {
                let mut existing = match read_existing_text_for_write(&guarded) {
                    Ok(text) => text,
                    Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
                    Err(e) => {
                        return Err(FileToolError::Io {
                            context: t("fileTools.readFileFailed"),
                            source: e,
                        });
                    }
                };
                existing.push_str(&request.content);
                self.team_memory_secret_guard
                    .validate_write(path, &existing)?;
                write_text_preserving_existing_encoding(path, &existing, existing_encoding)?;
            }
        }

        Ok(WriteResult {
            path: path.clone(),
            bytes_written: request.content.len(),
            backup_path,
        })
    }

    /// 暴露路径守卫。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }
}

/// WriteTool 需要保留已有文件编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteEncoding {
    /// UTF-8 文本。
    Utf8,
    /// 带 BOM 的 UTF-16LE 文本。
    Utf16Le,
}

/// 检测已有文件的写回编码。
fn detect_existing_write_encoding(path: &poem_permission::GuardedPath) -> WriteEncoding {
    match path.read_bytes() {
        Ok(bytes) if bytes.starts_with(&[0xff, 0xfe]) => WriteEncoding::Utf16Le,
        _ => WriteEncoding::Utf8,
    }
}

/// 按 TS `readFileSyncWithMetadata` 的 Write 路径读取已有文件文本。
fn read_existing_text_for_write(
    path: &poem_permission::GuardedPath,
) -> Result<String, std::io::Error> {
    let bytes = path.read_bytes()?;
    let content = if bytes.starts_with(&[0xff, 0xfe]) {
        decode_utf16le_bom_for_write(&bytes)
    } else {
        String::from_utf8(bytes).map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
    }?;
    Ok(content.replace("\r\n", "\n"))
}

/// 写入文本，并在覆盖已有 UTF-16LE BOM 文件时保留编码。
fn write_text_preserving_existing_encoding(
    path: &Path,
    content: &str,
    encoding: WriteEncoding,
) -> Result<(), FileToolError> {
    match encoding {
        WriteEncoding::Utf8 => atomic_write_text(path, content).map_err(FileToolError::from),
        WriteEncoding::Utf16Le => {
            let mut bytes = vec![0xff, 0xfe];
            for unit in content.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            atomic_write_bytes(path, &bytes).map_err(FileToolError::from)
        }
    }
}

/// 解码带 BOM 的 UTF-16LE 文本。
fn decode_utf16le_bom_for_write(bytes: &[u8]) -> Result<String, std::io::Error> {
    let body = &bytes[2..];
    if !body.len().is_multiple_of(2) {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            t("fileTools.utf16leInvalidLength"),
        ));
    }
    let units = body
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| {
        std::io::Error::new(ErrorKind::InvalidData, t("fileTools.invalidUtf16leContent"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileToolInternalPathContext;
    use poem_permission::EditableInternalPathContext;
    use poem_permission::PathGuard;
    use poem_permission::ReadableInternalPathContext;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-write-test-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// 编码带 BOM 的 UTF-16LE 测试内容。
    fn utf16le_bom_bytes(content: &str) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xfe];
        for unit in content.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    /// 解码带 BOM 的 UTF-16LE 测试内容。
    fn decode_utf16le_bom_for_test(bytes: &[u8]) -> String {
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn write_overwrite() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("test.txt");
        let tool = FileWriteTool::new(guard);
        let result = tool
            .write(FileWriteRequest::overwrite(
                path.clone(),
                "hello".to_string(),
            ))
            .unwrap();
        assert_eq!(result.bytes_written, 5);
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
    }

    /// 校验默认无 internal context 时仍按原 PathGuard 拒绝工作区外写入。
    #[test]
    fn write_internal_path_without_context_still_requires_guard_root() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let path = internal.join("scratchpad").join("note.md");

        let result = FileWriteTool::new(guard).write(FileWriteRequest::overwrite(
            path.clone(),
            "internal".to_string(),
        ));

        assert!(result.is_err());
        assert!(!path.exists());
    }

    /// 校验有 editable internal context 时，对齐 TS 允许写入当前 session scratchpad。
    #[test]
    fn write_internal_scratchpad_path_with_context_bypasses_workspace_guard_like_ts() {
        let workspace = test_root();
        let internal = test_root();
        let scratchpad_dir = internal.join("scratchpad");
        let guard = PathGuard::new([workspace]).unwrap();
        let path = scratchpad_dir.join("note.md");
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            scratchpad_dir: Some(scratchpad_dir.display().to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileWriteTool::new(guard)
            .with_internal_path_context(context)
            .write(FileWriteRequest::overwrite(
                path.clone(),
                "internal note".to_string(),
            ))
            .unwrap();

        assert_eq!(result.path, path);
        assert_eq!(fs::read_to_string(&path).unwrap(), "internal note");
    }

    /// 校验 editable internal context 使用目录边界判断，不允许 scratchpad-evil 前缀绕过。
    #[test]
    fn write_internal_path_context_rejects_prefix_sibling_bypass() {
        let workspace = test_root();
        let internal = test_root();
        let scratchpad_dir = internal.join("scratchpad");
        let guard = PathGuard::new([workspace]).unwrap();
        let path = internal.join("scratchpad-evil").join("note.md");
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            scratchpad_dir: Some(scratchpad_dir.display().to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileWriteTool::new(guard)
            .with_internal_path_context(context)
            .write(FileWriteRequest::overwrite(
                path.clone(),
                "evil".to_string(),
            ));

        assert!(result.is_err());
        assert!(!path.exists());
    }

    /// 校验 readable-only internal context 不会被写入工具误用为 editable carve-out。
    #[test]
    fn write_internal_path_with_readable_only_context_still_requires_editable_context() {
        let workspace = test_root();
        let internal = test_root();
        let tool_results_dir = internal.join("tool-results");
        let guard = PathGuard::new([workspace]).unwrap();
        let path = tool_results_dir.join("out.txt");
        let context = FileToolInternalPathContext::readable(ReadableInternalPathContext {
            tool_results_dir: Some(tool_results_dir.display().to_string()),
            ..ReadableInternalPathContext::default()
        });

        let result = FileWriteTool::new(guard)
            .with_internal_path_context(context)
            .write(FileWriteRequest::overwrite(
                path.clone(),
                "evil".to_string(),
            ));

        assert!(result.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn write_append() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("test.txt");
        fs::write(&path, "hello").unwrap();
        let tool = FileWriteTool::new(guard);
        tool.write(FileWriteRequest::append(path.clone(), " world".to_string()))
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello world");
    }

    /// 追加到不存在的文件时视为空内容，直接创建文件。
    #[test]
    fn write_append_missing_file_creates_it() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("missing.txt");
        let tool = FileWriteTool::new(guard);
        tool.write(FileWriteRequest::append(path.clone(), "fresh".to_string()))
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh");
    }

    /// 追加时读取已有文件失败（此处为非法 UTF-8）必须报错，且不能截断原文件。
    #[test]
    fn write_append_read_failure_does_not_truncate_existing_file() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("broken.txt");
        let original: &[u8] = &[0x66, 0x6f, 0x80, 0x81];
        fs::write(&path, original).unwrap();
        let tool = FileWriteTool::new(guard);
        let result = tool.write(FileWriteRequest::append(path.clone(), " tail".to_string()));
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn write_create_new() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("new.txt");
        let tool = FileWriteTool::new(guard);
        let req = FileWriteRequest {
            path: path.clone(),
            content: "new".to_string(),
            mode: WriteMode::CreateNew,
            backup: false,
            expected_content: None,
        };
        tool.write(req).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    /// 校验 Write 按模型传入内容逐字节写入，不把 CRLF 或混合行尾归一化为 LF。
    #[test]
    fn write_preserves_explicit_line_endings() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("line-endings.txt");
        let tool = FileWriteTool::new(guard);
        let content = "alpha\r\nbeta\ngamma\r\ndelta".to_string();
        tool.write(FileWriteRequest::overwrite(path.clone(), content.clone()))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }

    /// 校验覆盖已有 UTF-16LE BOM 文件时，Write 对齐 TS 保留原编码。
    #[test]
    fn write_preserves_existing_utf16le_encoding() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("utf16.txt");
        fs::write(&path, utf16le_bom_bytes("old")).unwrap();
        let tool = FileWriteTool::new(guard);
        tool.write(FileWriteRequest::overwrite(path.clone(), "new".to_string()))
            .unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(decode_utf16le_bom_for_test(&bytes), "new");
    }

    /// 校验防过时检查对齐 TS：读取已有文件时先把 CRLF 归一化为 LF。
    #[test]
    fn write_expected_content_normalizes_existing_crlf() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("crlf.txt");
        fs::write(&path, "alpha\r\nbeta").unwrap();
        let tool = FileWriteTool::new(guard);
        tool.write(
            FileWriteRequest::overwrite(path.clone(), "new".to_string())
                .with_expected_content("alpha\nbeta".to_string()),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn write_backup() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("test.txt");
        fs::write(&path, "original").unwrap();
        let tool = FileWriteTool::new(guard);
        let result = tool
            .write(FileWriteRequest::overwrite(path.clone(), "updated".to_string()).with_backup())
            .unwrap();
        assert!(result.backup_path.is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), "updated");
    }

    /// 校验防过时检查通过。
    #[test]
    fn write_staleness_check_passes() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("stale.txt");
        fs::write(&path, "current").unwrap();
        let tool = FileWriteTool::new(guard);
        tool.write(
            FileWriteRequest::overwrite(path.clone(), "new".to_string())
                .with_expected_content("current".to_string()),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    /// 校验防过时检查失败。
    #[test]
    fn write_staleness_check_fails() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("stale.txt");
        fs::write(&path, "modified").unwrap();
        let tool = FileWriteTool::new(guard);
        let result = tool.write(
            FileWriteRequest::overwrite(path.clone(), "new".to_string())
                .with_expected_content("old".to_string()),
        );
        assert!(result.is_err());
        // 原文件不变
        assert_eq!(fs::read_to_string(&path).unwrap(), "modified");
    }

    /// 校验 Write 写入团队记忆路径时拒绝高置信 secret。
    #[test]
    fn write_rejects_secret_inside_team_memory() {
        let root = test_root();
        let team_root = root.join("team");
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = team_root.join("MEMORY.md");
        let tool = FileWriteTool::new(guard).with_team_memory_root(&team_root);
        let result = tool.write(FileWriteRequest::overwrite(
            path.clone(),
            "ghp_123456789012345678901234567890123456".to_string(),
        ));
        assert!(result.is_err());
        assert!(!path.exists());
    }

    /// 校验 Append 模式会扫描合并后的团队记忆内容。
    #[test]
    fn write_append_rejects_secret_inside_team_memory() {
        let root = test_root();
        let team_root = root.join("team");
        fs::create_dir_all(&team_root).unwrap();
        let path = team_root.join("MEMORY.md");
        fs::write(&path, "safe\n").unwrap();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let tool = FileWriteTool::new(guard).with_team_memory_root(&team_root);
        let result = tool.write(FileWriteRequest::append(
            path.clone(),
            "npm_123456789012345678901234567890123456".to_string(),
        ));
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "safe\n");
    }

    /// 校验 team memory 根目录之外不触发 secret guard，避免前缀路径误判。
    #[test]
    fn write_does_not_scan_team_memory_prefix_sibling() {
        let root = test_root();
        let team_root = root.join("team");
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("team-evil").join("MEMORY.md");
        let tool = FileWriteTool::new(guard).with_team_memory_root(&team_root);
        tool.write(FileWriteRequest::overwrite(
            path.clone(),
            "ghp_123456789012345678901234567890123456".to_string(),
        ))
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "ghp_123456789012345678901234567890123456"
        );
    }
}
