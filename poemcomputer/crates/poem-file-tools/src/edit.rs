//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：edit.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::FileToolError;
use crate::internal_permission::{FileToolInternalPathContext, guard_editable_path};
use crate::secret_guard::TeamMemorySecretGuard;
use poem_i18n::{t, t_with_params};
use poem_permission::PathGuard;
use poem_session::{atomic_write_bytes, atomic_write_text};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// TS FileEditTool 的最大可编辑文件大小：1 GiB。
const MAX_EDIT_FILE_SIZE_BYTES: u64 = 1024 * 1024 * 1024;

/// 文件编辑请求。
///
/// 请求使用精确字符串替换，避免模糊修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEditRequest {
    /// 目标路径。
    pub path: PathBuf,
    /// 旧文本。
    pub old_text: String,
    /// 新文本。
    pub new_text: String,
    /// 是否替换所有匹配项。
    ///
    /// 为 `true` 时替换所有出现的旧文本；为 `false` 时要求旧文本恰好出现一次。
    pub replace_all: bool,
}

/// 单个多编辑条目。
///
/// 字段对齐 TS MultiEdit/FileEdit 的 `edits[]` 元素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMultiEditItem {
    /// 旧文本。
    pub old_text: String,
    /// 新文本。
    pub new_text: String,
    /// 是否替换所有匹配项。
    pub replace_all: bool,
}

/// 多编辑请求。
///
/// 所有编辑在内存中按顺序验证并应用；任一编辑失败时不会写出部分结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMultiEditRequest {
    /// 目标路径。
    pub path: PathBuf,
    /// 按顺序应用的编辑列表。
    pub edits: Vec<FileMultiEditItem>,
}

/// 文件编辑结果。
///
/// 结果包含规范化路径以及实际用于替换的文本，供协议层生成 TS 兼容输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEditResult {
    /// 规范化路径。
    pub path: PathBuf,
    /// 实际从文件中匹配到的旧文本。
    pub actual_old_text: String,
    /// 实际写入文件的新文本。
    pub actual_new_text: String,
    /// 传入工具的归一化新文本。
    ///
    /// 该字段对齐 TS `normalizeFileEditInput` 后的 `new_string`：会反映
    /// desanitize 和非 Markdown 尾随空白清理，但不包含后续 quote-style 保留。
    pub normalized_new_text: String,
    /// 编辑前按 TS 读取语义归一化后的完整文件内容。
    pub original_content: String,
    /// 编辑后按 TS 读取语义归一化后的完整文件内容。
    pub updated_content: String,
}

/// 单个多编辑的实际应用结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMultiEditApplied {
    /// 实际从文件中匹配到的旧文本。
    pub actual_old_text: String,
    /// 实际写入文件的新文本。
    pub actual_new_text: String,
    /// 传入工具的归一化新文本。
    ///
    /// 该字段对齐 TS `normalizeFileEditInput` 后的单条 `new_string`。
    pub normalized_new_text: String,
    /// 是否替换所有匹配项。
    pub replace_all: bool,
}

/// 多编辑结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMultiEditResult {
    /// 规范化路径。
    pub path: PathBuf,
    /// 编辑前按 TS 读取语义归一化后的完整文件内容。
    pub original_content: String,
    /// 编辑后按 TS 读取语义归一化后的完整文件内容。
    pub updated_content: String,
    /// 每个编辑的实际应用文本。
    pub applied_edits: Vec<FileMultiEditApplied>,
}

/// 文件编辑工具。
///
/// 工具先读取 UTF-8 文本，确认旧文本唯一出现，再原子写回。
#[derive(Debug, Clone)]
pub struct FileEditTool {
    /// 路径守卫。
    guard: PathGuard,
    /// 团队记忆 secret 防护。
    team_memory_secret_guard: TeamMemorySecretGuard,
    /// 显式注入的 TS internal editable path carve-out 上下文。
    internal_path_context: Option<FileToolInternalPathContext>,
}

impl FileEditTool {
    /// 创建文件编辑工具。
    ///
    /// `guard` 是路径守卫；返回值不读取或写入文件。
    pub fn new(guard: PathGuard) -> Self {
        Self {
            guard,
            team_memory_secret_guard: TeamMemorySecretGuard::disabled(),
            internal_path_context: None,
        }
    }

    /// 配置团队记忆根目录。
    ///
    /// `root` 是团队记忆目录；启用后编辑该目录的内容会先按 TS team memory secret guard 规则扫描。
    pub fn with_team_memory_root(mut self, root: impl AsRef<Path>) -> Self {
        self.team_memory_secret_guard = TeamMemorySecretGuard::with_root(root.as_ref());
        self
    }

    /// 配置 internal editable path carve-out 上下文。
    ///
    /// 未配置时保持原 PathGuard-only 行为；配置后仅当普通 guard 拒绝且
    /// `check_editable_internal_path_with_context` 明确允许时，才按 TS 内部路径规则继续编辑。
    pub fn with_internal_path_context(mut self, context: FileToolInternalPathContext) -> Self {
        self.internal_path_context = Some(context);
        self
    }

    /// 使用新的路径守卫复用当前编辑保护配置。
    ///
    /// `guard` 是调用方为已授权路径构造的临时守卫；团队记忆 secret guard 等保护保持不变。
    pub fn with_guard(&self, guard: PathGuard) -> Self {
        Self {
            guard,
            team_memory_secret_guard: self.team_memory_secret_guard.clone(),
            internal_path_context: self.internal_path_context.clone(),
        }
    }

    /// 按 FileEditTool 的编码和行尾语义读取当前文件内容。
    ///
    /// 该方法供协议层在执行编辑前做陈旧状态校验；返回值已经按 TS 规则把 CRLF 规整为 LF。
    pub fn read_current_content_for_edit(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<String, FileToolError> {
        let guarded = guard_editable_path(
            &self.guard,
            self.internal_path_context.as_ref(),
            path.as_ref(),
        )?;
        ensure_editable_file_size(&guarded.normalized)?;
        read_file_for_edit(&guarded, false).map(|file| file.content)
    }

    /// 执行精确替换。
    ///
    /// `request` 是编辑请求；返回值是规范化目标路径。
    /// 当 `replace_all` 为 `false` 时，旧文本必须恰好出现一次；为 `true` 时替换所有匹配项。
    /// 旧文本不存在时返回错误。
    pub fn edit(&self, request: FileEditRequest) -> Result<FileEditResult, FileToolError> {
        let guarded = guard_editable_path(
            &self.guard,
            self.internal_path_context.as_ref(),
            &request.path,
        )?;
        if guarded
            .normalized
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ipynb"))
        {
            return Err(FileToolError::Io {
                context: t("fileTools.jupyterNotebookRejected"),
                source: std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "notebook requires NotebookEdit",
                ),
            });
        }
        ensure_editable_file_size(&guarded.normalized)?;
        let file = read_file_for_edit(&guarded, request.old_text.is_empty())?;
        let content = file.content;
        if request.old_text == request.new_text {
            return Err(FileToolError::Io {
                context: t("fileTools.identicalEditRejected"),
                source: std::io::Error::new(ErrorKind::InvalidInput, "old_text equals new_text"),
            });
        }
        if request.old_text.is_empty() {
            if content.trim().is_empty() {
                if let Some(parent) = guarded.normalized.parent() {
                    fs::create_dir_all(parent).map_err(|error| FileToolError::Io {
                        context: t("fileTools.createParentDirFailed"),
                        source: error,
                    })?;
                }
                self.team_memory_secret_guard
                    .validate_write(&guarded.normalized, &request.new_text)?;
                write_file_for_edit(&guarded.normalized, &request.new_text, &file.metadata)?;
                return Ok(FileEditResult {
                    path: guarded.normalized,
                    actual_old_text: String::new(),
                    actual_new_text: request.new_text.clone(),
                    normalized_new_text: request.new_text.clone(),
                    original_content: content,
                    updated_content: request.new_text,
                });
            }
            return Err(FileToolError::Io {
                context: t("fileTools.emptyOldTextNonEmpty"),
                source: std::io::Error::new(ErrorKind::AlreadyExists, "file already exists"),
            });
        }
        let is_markdown = is_markdown_path(&guarded.normalized);
        let normalized_edit =
            normalize_edit_strings(&content, &request.old_text, &request.new_text, is_markdown);
        let actual_old_text = find_actual_string(&content, &normalized_edit.old_text)
            .ok_or(FileToolError::NonUniqueMatch { count: 0 })?;
        let actual_new_text = preserve_quote_style(
            &normalized_edit.old_text,
            &actual_old_text,
            &normalized_edit.new_text,
        );
        let normalized_new_text = normalized_edit.new_text.clone();
        let count = content.matches(&actual_old_text).count();
        if count == 0 {
            return Err(FileToolError::NonUniqueMatch { count });
        }
        if !request.replace_all && count != 1 {
            return Err(FileToolError::NonUniqueMatch { count });
        }
        let updated = apply_edit_to_file(
            &content,
            &actual_old_text,
            &actual_new_text,
            request.replace_all,
        );
        if updated == content {
            return Err(FileToolError::NonUniqueMatch { count: 0 });
        }
        validate_settings_edit_if_needed(&guarded.normalized, &content, &updated)?;
        self.team_memory_secret_guard
            .validate_write(&guarded.normalized, &updated)?;
        write_file_for_edit(&guarded.normalized, &updated, &file.metadata)?;
        Ok(FileEditResult {
            path: guarded.normalized,
            actual_old_text,
            actual_new_text,
            normalized_new_text,
            original_content: content,
            updated_content: updated,
        })
    }

    /// 按 TS `getPatchForEdits` 语义原子执行多段编辑。
    ///
    /// 编辑按输入顺序应用到内存副本；如果任一条无法匹配、匹配不唯一、与前序
    /// `new_text` 冲突或触发设置/secret 校验，则不写出文件。
    pub fn multi_edit(
        &self,
        request: FileMultiEditRequest,
    ) -> Result<FileMultiEditResult, FileToolError> {
        let guarded = guard_editable_path(
            &self.guard,
            self.internal_path_context.as_ref(),
            &request.path,
        )?;
        if guarded
            .normalized
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ipynb"))
        {
            return Err(FileToolError::Io {
                context: t("fileTools.jupyterNotebookRejected"),
                source: std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "notebook requires NotebookEdit",
                ),
            });
        }
        if request.edits.is_empty() {
            return Err(FileToolError::Io {
                context: t("fileTools.multiEditEmpty"),
                source: std::io::Error::new(ErrorKind::InvalidInput, "empty edits"),
            });
        }
        ensure_editable_file_size(&guarded.normalized)?;
        let file = read_file_for_edit(&guarded, request.edits[0].old_text.is_empty())?;
        let original_content = file.content;
        let mut updated_content = original_content.clone();
        let mut applied_new_strings: Vec<String> = Vec::new();
        let mut applied_edits = Vec::with_capacity(request.edits.len());
        let is_markdown = is_markdown_path(&guarded.normalized);

        for edit in request.edits {
            if edit.old_text == edit.new_text {
                return Err(FileToolError::Io {
                    context: t("fileTools.identicalEditRejected"),
                    source: std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "old_text equals new_text",
                    ),
                });
            }
            let old_text_to_check = edit.old_text.trim_end_matches('\n');
            if !old_text_to_check.is_empty()
                && applied_new_strings
                    .iter()
                    .any(|previous| previous.contains(old_text_to_check))
            {
                return Err(FileToolError::Io {
                    context: "Cannot edit file: old_string is a substring of a new_string from a previous edit.".to_string(),
                    source: std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "old_text overlaps previous new_text",
                    ),
                });
            }

            let previous_content = updated_content.clone();
            let (actual_old_text, actual_new_text, normalized_new_text) =
                if edit.old_text.is_empty() {
                    (String::new(), edit.new_text.clone(), edit.new_text.clone())
                } else {
                    let normalized_edit = normalize_edit_strings(
                        &updated_content,
                        &edit.old_text,
                        &edit.new_text,
                        is_markdown,
                    );
                    let actual_old_text =
                        find_actual_string(&updated_content, &normalized_edit.old_text)
                            .ok_or(FileToolError::NonUniqueMatch { count: 0 })?;
                    let actual_new_text = preserve_quote_style(
                        &normalized_edit.old_text,
                        &actual_old_text,
                        &normalized_edit.new_text,
                    );
                    let normalized_new_text = normalized_edit.new_text.clone();
                    let count = updated_content.matches(&actual_old_text).count();
                    if count == 0 {
                        return Err(FileToolError::NonUniqueMatch { count });
                    }
                    if !edit.replace_all && count != 1 {
                        return Err(FileToolError::NonUniqueMatch { count });
                    }
                    (actual_old_text, actual_new_text, normalized_new_text)
                };

            updated_content = if edit.old_text.is_empty() {
                actual_new_text.clone()
            } else {
                apply_edit_to_file(
                    &updated_content,
                    &actual_old_text,
                    &actual_new_text,
                    edit.replace_all,
                )
            };
            if updated_content == previous_content {
                return Err(FileToolError::NonUniqueMatch { count: 0 });
            }
            applied_new_strings.push(edit.new_text);
            applied_edits.push(FileMultiEditApplied {
                actual_old_text,
                actual_new_text,
                normalized_new_text,
                replace_all: edit.replace_all,
            });
        }

        if updated_content == original_content {
            return Err(FileToolError::Io {
                context: "Original and edited file match exactly. Failed to apply edit."
                    .to_string(),
                source: std::io::Error::new(ErrorKind::InvalidInput, "no changes"),
            });
        }
        validate_settings_edit_if_needed(&guarded.normalized, &original_content, &updated_content)?;
        self.team_memory_secret_guard
            .validate_write(&guarded.normalized, &updated_content)?;
        if let Some(parent) = guarded.normalized.parent() {
            fs::create_dir_all(parent).map_err(|error| FileToolError::Io {
                context: t("fileTools.createParentDirFailed"),
                source: error,
            })?;
        }
        write_file_for_edit(&guarded.normalized, &updated_content, &file.metadata)?;
        Ok(FileMultiEditResult {
            path: guarded.normalized,
            original_content,
            updated_content,
            applied_edits,
        })
    }

    /// 暴露路径守卫。
    ///
    /// 返回值只允许调用方复用相同的路径边界，不授予额外文件系统权限。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }
}

/// 按 TS FileEditTool 的 1 GiB 上限拒绝超大文件，避免编辑前整文件读入内存。
fn ensure_editable_file_size(path: &Path) -> Result<(), FileToolError> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() > MAX_EDIT_FILE_SIZE_BYTES => Err(FileToolError::Io {
            context: t_with_params(
                "fileTools.editFileTooLarge",
                &[
                    ("size", &metadata.len().to_string()),
                    ("max", &MAX_EDIT_FILE_SIZE_BYTES.to_string()),
                ],
            ),
            source: std::io::Error::new(
                ErrorKind::InvalidInput,
                t("fileTools.editFileTooLargeSource"),
            ),
        }),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(FileToolError::Io {
            context: t("fileTools.editStatFailed"),
            source: error,
        }),
    }
}

/// TS FileEditTool 支持的编辑文件编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditFileEncoding {
    /// UTF-8。
    Utf8,
    /// 带 BOM 或按 TS 检测为 UTF-16LE 的文件。
    Utf16Le,
}

/// TS FileEditTool 支持的原始行尾风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditLineEndings {
    /// LF 行尾。
    Lf,
    /// CRLF 行尾。
    Crlf,
}

/// 编辑文件元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EditFileMetadata {
    /// 写回编码。
    encoding: EditFileEncoding,
    /// 写回行尾风格。
    line_endings: EditLineEndings,
}

/// 按 TS `readFileSyncWithMetadata` 读取编辑文件。
///
/// 返回内容会把 CRLF 规整为 LF，但保留原编码和行尾风格用于写回。
fn read_file_for_edit(
    path: &poem_permission::GuardedPath,
    allow_missing: bool,
) -> Result<EditFileWithMetadata, FileToolError> {
    match path.read_bytes() {
        Ok(bytes) => decode_file_for_edit(&bytes),
        Err(error) if error.kind() == ErrorKind::NotFound && allow_missing => {
            Ok(EditFileWithMetadata {
                content: String::new(),
                metadata: EditFileMetadata {
                    encoding: EditFileEncoding::Utf8,
                    line_endings: EditLineEndings::Lf,
                },
            })
        }
        Err(error) => Err(FileToolError::Io {
            context: t("fileTools.editReadFailed"),
            source: error,
        }),
    }
}

/// 带元数据的编辑文件内容。
#[derive(Debug, Clone, PartialEq, Eq)]
struct EditFileWithMetadata {
    /// 已按 TS 规则归一化 CRLF 的内容。
    content: String,
    /// 原始写回元数据。
    metadata: EditFileMetadata,
}

/// 解码编辑文件字节。
fn decode_file_for_edit(bytes: &[u8]) -> Result<EditFileWithMetadata, FileToolError> {
    let encoding = if bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe {
        EditFileEncoding::Utf16Le
    } else {
        EditFileEncoding::Utf8
    };
    let raw = match encoding {
        EditFileEncoding::Utf8 => {
            String::from_utf8(bytes.to_vec()).map_err(|_| FileToolError::Io {
                context: t("fileTools.editReadFailed"),
                source: std::io::Error::new(ErrorKind::InvalidData, t("fileTools.notUtf8")),
            })?
        }
        EditFileEncoding::Utf16Le => decode_utf16le_with_optional_bom(bytes)?,
    };
    let line_endings = detect_line_endings_for_string(&raw);
    Ok(EditFileWithMetadata {
        content: raw.replace("\r\n", "\n"),
        metadata: EditFileMetadata {
            encoding,
            line_endings,
        },
    })
}

/// 解码 UTF-16LE，允许并剥离开头 BOM。
fn decode_utf16le_with_optional_bom(bytes: &[u8]) -> Result<String, FileToolError> {
    let body = if bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe {
        &bytes[2..]
    } else {
        bytes
    };
    if body.len() % 2 != 0 {
        return Err(FileToolError::Io {
            context: t("fileTools.editReadFailed"),
            source: std::io::Error::new(
                ErrorKind::InvalidData,
                t("fileTools.utf16leInvalidLength"),
            ),
        });
    }
    let units = body
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| FileToolError::Io {
        context: t("fileTools.editReadFailed"),
        source: std::io::Error::new(ErrorKind::InvalidData, t("fileTools.invalidUtf16leContent")),
    })
}

/// 检测 TS `detectLineEndingsForString` 的行尾风格。
fn detect_line_endings_for_string(content: &str) -> EditLineEndings {
    let mut crlf_count = 0usize;
    let mut lf_count = 0usize;
    let mut previous = None;
    for character in content.chars() {
        if character == '\n' {
            if previous == Some('\r') {
                crlf_count += 1;
            } else {
                lf_count += 1;
            }
        }
        previous = Some(character);
    }
    if crlf_count > lf_count {
        EditLineEndings::Crlf
    } else {
        EditLineEndings::Lf
    }
}

/// 按 TS `writeTextContent` 写回编辑结果。
fn write_file_for_edit(
    path: &Path,
    content: &str,
    metadata: &EditFileMetadata,
) -> Result<(), FileToolError> {
    let mut to_write = content.to_string();
    if metadata.line_endings == EditLineEndings::Crlf {
        to_write = to_write
            .replace("\r\n", "\n")
            .split('\n')
            .collect::<Vec<_>>()
            .join("\r\n");
    }
    match metadata.encoding {
        EditFileEncoding::Utf8 => atomic_write_text(path, &to_write).map_err(FileToolError::from),
        EditFileEncoding::Utf16Le => {
            let mut bytes = vec![0xff, 0xfe];
            for unit in to_write.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            atomic_write_bytes(path, &bytes).map_err(FileToolError::from)
        }
    }
}

/// 按 TS FileEditTool 的设置文件保护规则校验编辑结果。
///
/// `path` 是规范化后的目标路径；`original` 是编辑前文本；`updated` 是编辑后文本。
/// 仅当目标是 `.poem/settings.json` 或 `.poem/settings.local.json`，且编辑前内容通过当前 Rust settings schema 子集时，
/// 才阻止编辑后内容变成非法 JSON、非对象、未知顶层字段或明显类型/枚举错误。
fn validate_settings_edit_if_needed(
    path: &Path,
    original: &str,
    updated: &str,
) -> Result<(), FileToolError> {
    if !is_poem_settings_path(path) || validate_settings_schema_subset(original).is_err() {
        return Ok(());
    }
    if validate_settings_schema_subset(updated).is_ok() {
        return Ok(());
    }
    let error = validate_settings_schema_subset(updated)
        .err()
        .unwrap_or_else(|| "settings edit would produce invalid settings".to_string());
    Err(FileToolError::Io {
        context: "Poem Code settings.json validation failed after edit".to_string(),
        source: std::io::Error::new(ErrorKind::InvalidInput, error),
    })
}

/// 判断路径是否是 Poem 设置文件。
///
/// `path` 是目标路径；返回值对齐 TS 旧版设置路径判断中基于 `.poem/settings*.json` 的核心规则。
fn is_poem_settings_path(path: &Path) -> bool {
    let mut components = path.components().rev();
    let Some(Component::Normal(file_name)) = components.next() else {
        return false;
    };
    let file_name = file_name.to_string_lossy();
    if !file_name.eq_ignore_ascii_case("settings.json")
        && !file_name.eq_ignore_ascii_case("settings.local.json")
    {
        return false;
    }
    let Some(Component::Normal(parent)) = components.next() else {
        return false;
    };
    parent.to_string_lossy().eq_ignore_ascii_case(".poem")
}

/// 判断文本是否是合法 JSON 对象。
///
/// `content` 是待校验设置文件内容；返回值只接受 JSON object，拒绝数组、字符串和其他 JSON 值。
fn validate_settings_schema_subset(content: &str) -> Result<(), String> {
    let value =
        serde_json::from_str::<Value>(content).map_err(|error| format!("Invalid JSON: {error}"))?;
    let Some(object) = value.as_object() else {
        return Err("Invalid or malformed JSON".to_string());
    };
    let allowed_keys = settings_top_level_keys();
    for (key, value) in object {
        if !allowed_keys.contains(key.as_str()) {
            return Err(format!("Unrecognized field: {key}"));
        }
        validate_settings_field(key, value)?;
    }
    Ok(())
}

/// 返回 Rust 已迁移 settings schema 子集允许的顶层字段。
///
/// 列表来自 TS `SettingsSchema().strict()` 的稳定字段；feature gate 字段也保守列入，避免在 Rust 迁移阶段误伤已有配置。
fn settings_top_level_keys() -> BTreeSet<&'static str> {
    [
        "$schema",
        "apiKeyHelper",
        "awsCredentialExport",
        "awsAuthRefresh",
        "gcpAuthRefresh",
        "xaaIdp",
        "fileSuggestion",
        "respectGitignore",
        "cleanupPeriodDays",
        "env",
        "attribution",
        "includeCoAuthoredBy",
        "includeGitInstructions",
        "permissions",
        "model",
        "availableModels",
        "modelOverrides",
        "enableAllProjectMcpServers",
        "disabledMcpjsonServers",
        "allowedMcpServers",
        "deniedMcpServers",
        "hooks",
        "worktree",
        "disableAllHooks",
        "defaultShell",
        "allowManagedHooksOnly",
        "allowedHttpHookUrls",
        "httpHookAllowedEnvVars",
        "allowManagedPermissionRulesOnly",
        "allowManagedMcpServersOnly",
        "strictPluginOnlyCustomization",
        "statusLine",
        "enabledPlugins",
        "extraKnownMarketplaces",
        "strictKnownMarketplaces",
        "blockedMarketplaces",
        "forceLoginMethod",
        "forceLoginOrgUUID",
        "otelHeadersHelper",
        "outputStyle",
        "language",
        "skipWebFetchPreflight",
        "sandbox",
        "feedbackSurveyRate",
        "spinnerTipsEnabled",
        "spinnerVerbs",
        "spinnerTipsOverride",
        "syntaxHighlightingDisabled",
        "terminalTitleFromRename",
        "alwaysThinkingEnabled",
        "effortLevel",
        "advisorModel",
        "fastMode",
        "fastModePerSessionOptIn",
        "promptSuggestionEnabled",
        "showClearContextOnPlanAccept",
        "agent",
        "companyAnnouncements",
        "pluginConfigs",
        "remote",
        "autoUpdatesChannel",
        "disableDeepLinkRegistration",
        "minimumVersion",
        "plansDirectory",
        "classifierPermissionsEnabled",
        "minSleepDurationMs",
        "maxSleepDurationMs",
        "voiceEnabled",
        "assistant",
        "assistantName",
        "channelsEnabled",
        "allowedChannelPlugins",
        "defaultView",
        "prefersReducedMotion",
        "autoMemoryEnabled",
        "autoMemoryDirectory",
        "autoDreamEnabled",
        "showThinkingSummaries",
        "skipDangerousModePermissionPrompt",
        "skipAutoPermissionPrompt",
        "useAutoModeDuringPlan",
        "autoMode",
        "disableAutoMode",
        "sshConfigs",
        "poemaiMdExcludes",
        "pluginTrustMessage",
    ]
    .into_iter()
    .collect()
}

/// 校验 settings 顶层字段的稳定类型约束。
///
/// `key` 是字段名；`value` 是字段值。复杂未迁移结构只做对象/数组外形校验，避免伪造完整业务 schema。
fn validate_settings_field(key: &str, value: &Value) -> Result<(), String> {
    match key {
        "$schema" => validate_literal_string(
            key,
            value,
            "https://json.schemastore.org/poem-code-settings.json",
        ),
        "apiKeyHelper"
        | "awsCredentialExport"
        | "awsAuthRefresh"
        | "gcpAuthRefresh"
        | "model"
        | "forceLoginOrgUUID"
        | "otelHeadersHelper"
        | "outputStyle"
        | "language"
        | "advisorModel"
        | "agent"
        | "minimumVersion"
        | "plansDirectory"
        | "assistantName"
        | "autoMemoryDirectory"
        | "pluginTrustMessage" => validate_string(key, value),
        "respectGitignore"
        | "includeCoAuthoredBy"
        | "includeGitInstructions"
        | "enableAllProjectMcpServers"
        | "disableAllHooks"
        | "allowManagedHooksOnly"
        | "allowManagedPermissionRulesOnly"
        | "allowManagedMcpServersOnly"
        | "skipWebFetchPreflight"
        | "spinnerTipsEnabled"
        | "syntaxHighlightingDisabled"
        | "terminalTitleFromRename"
        | "alwaysThinkingEnabled"
        | "fastMode"
        | "fastModePerSessionOptIn"
        | "promptSuggestionEnabled"
        | "showClearContextOnPlanAccept"
        | "classifierPermissionsEnabled"
        | "voiceEnabled"
        | "assistant"
        | "channelsEnabled"
        | "prefersReducedMotion"
        | "autoMemoryEnabled"
        | "autoDreamEnabled"
        | "showThinkingSummaries"
        | "skipDangerousModePermissionPrompt"
        | "skipAutoPermissionPrompt"
        | "useAutoModeDuringPlan" => validate_bool(key, value),
        "cleanupPeriodDays" | "minSleepDurationMs" => validate_nonnegative_integer(key, value),
        "maxSleepDurationMs" => validate_integer_min(key, value, -1),
        "feedbackSurveyRate" => validate_number_range(key, value, 0.0, 1.0),
        "defaultShell" => validate_enum(key, value, &["bash", "powershell"]),
        "forceLoginMethod" => validate_enum(key, value, &["poemaiai", "console"]),
        "autoUpdatesChannel" => validate_enum(key, value, &["latest", "stable"]),
        "disableDeepLinkRegistration" | "disableAutoMode" => {
            validate_enum(key, value, &["disable"])
        }
        "effortLevel" => validate_enum(key, value, &["low", "medium", "high", "max"]),
        "defaultView" => validate_enum(key, value, &["chat", "transcript"]),
        "availableModels"
        | "disabledMcpjsonServers"
        | "allowedHttpHookUrls"
        | "httpHookAllowedEnvVars"
        | "companyAnnouncements"
        | "poemaiMdExcludes" => validate_string_array(key, value),
        "env" | "modelOverrides" => validate_string_record(key, value),
        "permissions" => validate_permissions(value),
        "fileSuggestion" => validate_command_object(key, value),
        "statusLine" => validate_command_object_with_optional_number(key, value, "padding"),
        "attribution" => validate_optional_string_fields(key, value, &["commit", "pr"]),
        "worktree" => validate_optional_string_array_fields(
            key,
            value,
            &["symlinkDirectories", "sparsePaths"],
        ),
        "remote" => validate_optional_string_fields(key, value, &["defaultEnvironmentId"]),
        "spinnerVerbs" => validate_spinner_verbs(value),
        "spinnerTipsOverride" => validate_spinner_tips_override(value),
        "strictPluginOnlyCustomization" => validate_strict_plugin_only_customization(value),
        "allowedMcpServers" | "deniedMcpServers" => validate_mcp_server_entries(key, value),
        "hooks" => validate_hooks(value),
        "sandbox" => validate_sandbox(value),
        "enabledPlugins" => validate_enabled_plugins(value),
        "extraKnownMarketplaces" => validate_extra_known_marketplaces(value),
        "strictKnownMarketplaces" | "blockedMarketplaces" => {
            validate_marketplace_source_array(key, value)
        }
        "pluginConfigs" => validate_plugin_configs(value),
        "allowedChannelPlugins" => validate_allowed_channel_plugins(value),
        "autoMode" => validate_auto_mode(value),
        "sshConfigs" => validate_ssh_configs(value),
        "xaaIdp" => validate_xaa_idp(value),
        other => Err(format!("No Rust settings validator for field: {other}")),
    }
}

/// 校验字符串字段。
fn validate_string(path: &str, value: &Value) -> Result<(), String> {
    value
        .as_str()
        .map(|_| ())
        .ok_or_else(|| format!("Expected string at {path}"))
}

/// 校验字面量字符串字段。
fn validate_literal_string(path: &str, value: &Value, expected: &str) -> Result<(), String> {
    match value.as_str() {
        Some(actual) if actual == expected => Ok(()),
        Some(_) => Err(format!("Invalid value at {path}. Expected {expected}")),
        None => Err(format!("Expected string at {path}")),
    }
}

/// 校验布尔字段。
fn validate_bool(path: &str, value: &Value) -> Result<(), String> {
    value
        .as_bool()
        .map(|_| ())
        .ok_or_else(|| format!("Expected boolean at {path}"))
}

/// 校验枚举字符串字段。
fn validate_enum(path: &str, value: &Value, allowed: &[&str]) -> Result<(), String> {
    let actual = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if allowed.contains(&actual) {
        Ok(())
    } else {
        Err(format!(
            "Invalid value at {path}. Expected one of: {}",
            allowed.join(" | ")
        ))
    }
}

/// 校验非负整数。
fn validate_nonnegative_integer(path: &str, value: &Value) -> Result<(), String> {
    validate_integer_min(path, value, 0)
}

/// 校验带最小值的整数。
fn validate_integer_min(path: &str, value: &Value, minimum: i64) -> Result<(), String> {
    let number = value
        .as_i64()
        .ok_or_else(|| format!("Expected integer at {path}"))?;
    if number >= minimum {
        Ok(())
    } else {
        Err(format!(
            "Number at {path} must be greater than or equal to {minimum}"
        ))
    }
}

/// 校验数字范围。
fn validate_number_range(
    path: &str,
    value: &Value,
    minimum: f64,
    maximum: f64,
) -> Result<(), String> {
    let number = value
        .as_f64()
        .ok_or_else(|| format!("Expected number at {path}"))?;
    if (minimum..=maximum).contains(&number) {
        Ok(())
    } else {
        Err(format!(
            "Number at {path} must be between {minimum} and {maximum}"
        ))
    }
}

/// 校验字符串数组字段。
fn validate_string_array(path: &str, value: &Value) -> Result<(), String> {
    let array = value
        .as_array()
        .ok_or_else(|| format!("Expected array at {path}"))?;
    for (index, item) in array.iter().enumerate() {
        validate_string(&format!("{path}.{index}"), item)?;
    }
    Ok(())
}

/// 校验可选字符串数组字段。
fn validate_optional_string_array(path: &str, value: Option<&Value>) -> Result<(), String> {
    if let Some(value) = value {
        validate_string_array(path, value)?;
    }
    Ok(())
}

/// 校验字符串字典字段。
fn validate_string_record(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for (key, item) in object {
        validate_string(&format!("{path}.{key}"), item)?;
    }
    Ok(())
}

/// 校验字符串键字典。
fn validate_object<'a>(
    path: &str,
    value: &'a Value,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))
}

/// 校验字符串、数字、布尔或字符串数组组成的配置值。
fn validate_plugin_config_value(path: &str, value: &Value) -> Result<(), String> {
    if value.is_string() || value.is_number() || value.is_boolean() {
        return Ok(());
    }
    if value.is_array() {
        return validate_string_array(path, value);
    }
    Err(format!(
        "Expected string, number, boolean, or string array at {path}"
    ))
}

/// 校验 settings.enabledPlugins。
///
/// TS schema 接受插件 ID 到 `boolean | string[] | undefined` 的字典；JSON 文件中不会出现 undefined，
/// 因此 Rust 只接受布尔值或字符串数组。
fn validate_enabled_plugins(value: &Value) -> Result<(), String> {
    let object = validate_object("enabledPlugins", value)?;
    for (plugin_id, item) in object {
        let path = format!("enabledPlugins.{plugin_id}");
        if item.is_boolean() {
            continue;
        }
        if item.is_array() {
            validate_string_array(&path, item)?;
            continue;
        }
        return Err(format!("Expected boolean or string array at {path}"));
    }
    Ok(())
}

/// 校验 XAA IdP 设置。
///
/// TS `SettingsSchema` 在 `POEM_CODE_ENABLE_XAA` 打开时要求 `issuer` 和 `clientId` 必填，
/// `callbackPort` 是可选正整数。Rust settings 编辑保护保守接受该历史字段，但必须防止写入会毒化
/// settings 源的非法结构。
fn validate_xaa_idp(value: &Value) -> Result<(), String> {
    let object = validate_object("xaaIdp", value)?;
    validate_url_string(
        "xaaIdp.issuer",
        object.get("issuer").unwrap_or(&Value::Null),
    )?;
    validate_string(
        "xaaIdp.clientId",
        object.get("clientId").unwrap_or(&Value::Null),
    )?;
    if let Some(callback_port) = object.get("callbackPort") {
        validate_positive_integer("xaaIdp.callbackPort", callback_port)?;
    }
    Ok(())
}

/// 校验权限设置对象的稳定字段。
fn validate_permissions(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at permissions".to_string())?;
    for (key, item) in object {
        match key.as_str() {
            "allow" | "deny" | "ask" | "additionalDirectories" => {
                validate_string_array(&format!("permissions.{key}"), item)?
            }
            "defaultMode" => validate_enum(
                "permissions.defaultMode",
                item,
                &[
                    "default",
                    "acceptEdits",
                    "bypassPermissions",
                    "plan",
                    "dontAsk",
                    "auto",
                ],
            )?,
            "disableBypassPermissionsMode" | "disableAutoMode" => {
                validate_enum(&format!("permissions.{key}"), item, &["disable"])?
            }
            _ => {}
        }
    }
    Ok(())
}

/// 校验 MCP allow/deny 条目数组。
///
/// TS `AllowedMcpServerEntrySchema` 和 `DeniedMcpServerEntrySchema` 要求每个条目只能且必须包含
/// `serverName`、`serverCommand`、`serverUrl` 三者之一。
fn validate_mcp_server_entries(path: &str, value: &Value) -> Result<(), String> {
    let array = value
        .as_array()
        .ok_or_else(|| format!("Expected array at {path}"))?;
    for (index, item) in array.iter().enumerate() {
        let item_path = format!("{path}.{index}");
        let object = item
            .as_object()
            .ok_or_else(|| format!("Expected object at {item_path}"))?;
        let mut defined = 0;
        if let Some(server_name) = object.get("serverName") {
            validate_server_name(&format!("{item_path}.serverName"), server_name)?;
            defined += 1;
        }
        if let Some(server_command) = object.get("serverCommand") {
            let command = server_command
                .as_array()
                .ok_or_else(|| format!("Expected array at {item_path}.serverCommand"))?;
            if command.is_empty() {
                return Err(format!(
                    "Array at {item_path}.serverCommand must have at least one element"
                ));
            }
            validate_string_array(&format!("{item_path}.serverCommand"), server_command)?;
            defined += 1;
        }
        if let Some(server_url) = object.get("serverUrl") {
            validate_string(&format!("{item_path}.serverUrl"), server_url)?;
            defined += 1;
        }
        if defined != 1 {
            return Err(format!(
                "Entry at {item_path} must have exactly one of serverName, serverCommand, or serverUrl"
            ));
        }
    }
    Ok(())
}

/// 校验 MCP serverName 字符集。
fn validate_server_name(path: &str, value: &Value) -> Result<(), String> {
    let name = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if name
        .chars()
        .all(|char| char.is_ascii_alphanumeric() || char == '-' || char == '_')
    {
        Ok(())
    } else {
        Err(format!(
            "Invalid value at {path}. Server name can only contain letters, numbers, hyphens, and underscores"
        ))
    }
}

/// 校验 `{ type: "command", command: string }` 对象。
fn validate_command_object(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    validate_literal_string(
        &format!("{path}.type"),
        object.get("type").unwrap_or(&Value::Null),
        "command",
    )?;
    validate_string(
        &format!("{path}.command"),
        object.get("command").unwrap_or(&Value::Null),
    )
}

/// 校验 command 对象及一个可选数值字段。
fn validate_command_object_with_optional_number(
    path: &str,
    value: &Value,
    optional_number_key: &str,
) -> Result<(), String> {
    validate_command_object(path, value)?;
    let Some(object) = value.as_object() else {
        // 即使其验证前提条件在未来被更改，也保持此辅助函数失败关闭。
        return Err(format!("Expected object at {path}"));
    };
    if let Some(number) = object.get(optional_number_key) {
        number
            .as_f64()
            .map(|_| ())
            .ok_or_else(|| format!("Expected number at {path}.{optional_number_key}"))?;
    }
    Ok(())
}

/// 校验可选字符串字段组成的对象。
fn validate_optional_string_fields(
    path: &str,
    value: &Value,
    fields: &[&str],
) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for field in fields {
        if let Some(item) = object.get(*field) {
            validate_string(&format!("{path}.{field}"), item)?;
        }
    }
    Ok(())
}

/// 校验可选字符串数组字段组成的对象。
fn validate_optional_string_array_fields(
    path: &str,
    value: &Value,
    fields: &[&str],
) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for field in fields {
        if let Some(item) = object.get(*field) {
            validate_string_array(&format!("{path}.{field}"), item)?;
        }
    }
    Ok(())
}

/// 校验 spinner verbs 设置。
fn validate_spinner_verbs(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at spinnerVerbs".to_string())?;
    validate_enum(
        "spinnerVerbs.mode",
        object.get("mode").unwrap_or(&Value::Null),
        &["append", "replace"],
    )?;
    validate_string_array(
        "spinnerVerbs.verbs",
        object.get("verbs").unwrap_or(&Value::Null),
    )
}

/// 校验 spinner tips override 设置。
fn validate_spinner_tips_override(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at spinnerTipsOverride".to_string())?;
    if let Some(item) = object.get("excludeDefault") {
        validate_bool("spinnerTipsOverride.excludeDefault", item)?;
    }
    validate_string_array(
        "spinnerTipsOverride.tips",
        object.get("tips").unwrap_or(&Value::Null),
    )
}

/// 校验 strictPluginOnlyCustomization 的布尔或表面数组。
fn validate_strict_plugin_only_customization(value: &Value) -> Result<(), String> {
    if value.is_boolean() {
        return Ok(());
    }
    let array = value
        .as_array()
        .ok_or_else(|| "Expected boolean or array at strictPluginOnlyCustomization".to_string())?;
    for (index, item) in array.iter().enumerate() {
        validate_enum(
            &format!("strictPluginOnlyCustomization.{index}"),
            item,
            &["skills", "agents", "hooks", "mcp"],
        )?;
    }
    Ok(())
}

/// 校验 extraKnownMarketplaces。
fn validate_extra_known_marketplaces(value: &Value) -> Result<(), String> {
    let object = validate_object("extraKnownMarketplaces", value)?;
    for (marketplace_name, entry) in object {
        let entry_path = format!("extraKnownMarketplaces.{marketplace_name}");
        let entry_object = validate_object(&entry_path, entry)?;
        let source = required_field(&entry_path, entry_object, "source")?;
        validate_marketplace_source(&format!("{entry_path}.source"), source)?;
        if let Some(source_object) = source.as_object()
            && source_object
                .get("source")
                .and_then(Value::as_str)
                .is_some_and(|source_type| source_type == "settings")
        {
            let source_name = source_object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Expected string at {entry_path}.source.name"))?;
            if source_name != marketplace_name {
                return Err(format!(
                    "Settings-sourced marketplace name at {entry_path}.source.name must match extraKnownMarketplaces key"
                ));
            }
        }
        if let Some(install_location) = entry_object.get("installLocation") {
            validate_string(&format!("{entry_path}.installLocation"), install_location)?;
        }
        if let Some(auto_update) = entry_object.get("autoUpdate") {
            validate_bool(&format!("{entry_path}.autoUpdate"), auto_update)?;
        }
    }
    Ok(())
}

/// 校验 marketplace source 数组。
fn validate_marketplace_source_array(path: &str, value: &Value) -> Result<(), String> {
    let array = value
        .as_array()
        .ok_or_else(|| format!("Expected array at {path}"))?;
    for (index, item) in array.iter().enumerate() {
        validate_marketplace_source(&format!("{path}.{index}"), item)?;
    }
    Ok(())
}

/// 校验 TS MarketplaceSourceSchema 的 settings-edit 子集。
fn validate_marketplace_source(path: &str, value: &Value) -> Result<(), String> {
    let object = validate_object(path, value)?;
    let source_type = object
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Expected string at {path}.source"))?;
    match source_type {
        "url" => {
            validate_url_string(&format!("{path}.url"), required_field(path, object, "url")?)?;
            if let Some(headers) = object.get("headers") {
                validate_string_record(&format!("{path}.headers"), headers)?;
            }
        }
        "github" => {
            validate_string(
                &format!("{path}.repo"),
                required_field(path, object, "repo")?,
            )?;
            validate_optional_string_field(path, object, "ref")?;
            validate_optional_string_field(path, object, "path")?;
            validate_optional_string_array(
                &format!("{path}.sparsePaths"),
                object.get("sparsePaths"),
            )?;
        }
        "git" => {
            validate_string(&format!("{path}.url"), required_field(path, object, "url")?)?;
            validate_optional_string_field(path, object, "ref")?;
            validate_optional_string_field(path, object, "path")?;
            validate_optional_string_array(
                &format!("{path}.sparsePaths"),
                object.get("sparsePaths"),
            )?;
        }
        "npm" => {
            let package = required_field(path, object, "package")?;
            validate_npm_package_name(&format!("{path}.package"), package)?;
        }
        "file" | "directory" => {
            validate_string(
                &format!("{path}.path"),
                required_field(path, object, "path")?,
            )?;
        }
        "hostPattern" => {
            validate_string(
                &format!("{path}.hostPattern"),
                required_field(path, object, "hostPattern")?,
            )?;
        }
        "pathPattern" => {
            validate_string(
                &format!("{path}.pathPattern"),
                required_field(path, object, "pathPattern")?,
            )?;
        }
        "settings" => validate_settings_marketplace_source(path, object)?,
        _ => {
            return Err(format!(
                "Invalid value at {path}.source. Expected marketplace source type"
            ));
        }
    }
    Ok(())
}

/// 校验 marketplace settings source。
fn validate_settings_marketplace_source(
    path: &str,
    object: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    let name = required_field(path, object, "name")?;
    validate_marketplace_name(&format!("{path}.name"), name, true)?;
    let plugins = required_field(path, object, "plugins")?
        .as_array()
        .ok_or_else(|| format!("Expected array at {path}.plugins"))?;
    for (index, plugin) in plugins.iter().enumerate() {
        validate_settings_marketplace_plugin(&format!("{path}.plugins.{index}"), plugin)?;
    }
    if let Some(owner) = object.get("owner") {
        validate_plugin_author(&format!("{path}.owner"), owner)?;
    }
    Ok(())
}

/// 校验 settings-sourced marketplace 的插件条目。
fn validate_settings_marketplace_plugin(path: &str, value: &Value) -> Result<(), String> {
    let object = validate_object(path, value)?;
    let name = required_field(path, object, "name")?;
    validate_plugin_name(&format!("{path}.name"), name)?;
    let source = required_field(path, object, "source")?;
    if source.is_string() {
        return Err(format!(
            "Plugins in a settings-sourced marketplace must use remote object sources at {path}.source"
        ));
    }
    validate_plugin_source(&format!("{path}.source"), source)?;
    validate_optional_string_field(path, object, "description")?;
    validate_optional_string_field(path, object, "version")?;
    if let Some(strict) = object.get("strict") {
        validate_bool(&format!("{path}.strict"), strict)?;
    }
    Ok(())
}

/// 校验 settings marketplace 内部 plugin source 的远程来源子集。
fn validate_plugin_source(path: &str, value: &Value) -> Result<(), String> {
    let object = validate_object(path, value)?;
    let source_type = object
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Expected string at {path}.source"))?;
    match source_type {
        "npm" => {
            validate_plugin_package_or_locator(
                &format!("{path}.package"),
                required_field(path, object, "package")?,
            )?;
            validate_optional_string_field(path, object, "version")?;
            if let Some(registry) = object.get("registry") {
                validate_url_string(&format!("{path}.registry"), registry)?;
            }
        }
        "pip" => {
            validate_string(
                &format!("{path}.package"),
                required_field(path, object, "package")?,
            )?;
            validate_optional_string_field(path, object, "version")?;
            if let Some(registry) = object.get("registry") {
                validate_url_string(&format!("{path}.registry"), registry)?;
            }
        }
        "url" => {
            validate_string(&format!("{path}.url"), required_field(path, object, "url")?)?;
            validate_optional_string_field(path, object, "ref")?;
            if let Some(sha) = object.get("sha") {
                validate_git_sha(&format!("{path}.sha"), sha)?;
            }
        }
        "github" => {
            validate_string(
                &format!("{path}.repo"),
                required_field(path, object, "repo")?,
            )?;
            validate_optional_string_field(path, object, "ref")?;
            if let Some(sha) = object.get("sha") {
                validate_git_sha(&format!("{path}.sha"), sha)?;
            }
        }
        "git-subdir" => {
            validate_string(&format!("{path}.url"), required_field(path, object, "url")?)?;
            validate_string(
                &format!("{path}.path"),
                required_field(path, object, "path")?,
            )?;
            validate_optional_string_field(path, object, "ref")?;
            if let Some(sha) = object.get("sha") {
                validate_git_sha(&format!("{path}.sha"), sha)?;
            }
        }
        _ => {
            return Err(format!(
                "Invalid value at {path}.source. Expected remote plugin source type"
            ));
        }
    }
    Ok(())
}

/// 校验插件作者字段。
fn validate_plugin_author(path: &str, value: &Value) -> Result<(), String> {
    let object = validate_object(path, value)?;
    let name = required_field(path, object, "name")?;
    validate_nonempty_string(&format!("{path}.name"), name)?;
    validate_optional_string_field(path, object, "email")?;
    validate_optional_string_field(path, object, "url")
}

/// 校验可选字符串字段。
fn validate_optional_string_field(
    path: &str,
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), String> {
    if let Some(value) = object.get(field) {
        validate_string(&format!("{path}.{field}"), value)?;
    }
    Ok(())
}

/// 校验非空字符串。
fn validate_nonempty_string(path: &str, value: &Value) -> Result<(), String> {
    let string = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if string.is_empty() {
        Err(format!("String at {path} cannot be empty"))
    } else {
        Ok(())
    }
}

/// 校验 marketplace 名称。
fn validate_marketplace_name(
    path: &str,
    value: &Value,
    reject_reserved_official: bool,
) -> Result<(), String> {
    let name = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if name.is_empty() {
        return Err(format!("Marketplace name at {path} cannot be empty"));
    }
    if name.contains(' ') {
        return Err(format!("Marketplace name at {path} cannot contain spaces"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") || name == "." {
        return Err(format!(
            "Marketplace name at {path} cannot contain path separators, .., or be ."
        ));
    }
    if !name.is_ascii() {
        return Err(format!("Marketplace name at {path} must be ASCII"));
    }
    let normalized = name.to_ascii_lowercase();
    if normalized == "inline" || normalized == "builtin" {
        return Err(format!("Marketplace name at {path} is reserved"));
    }
    if reject_reserved_official && OFFICIAL_MARKETPLACE_NAMES.contains(&normalized.as_str()) {
        return Err(format!(
            "Reserved official marketplace names cannot be used with settings sources at {path}"
        ));
    }
    if is_blocked_official_marketplace_name(&normalized) {
        return Err(format!(
            "Marketplace name at {path} impersonates an official marketplace"
        ));
    }
    Ok(())
}

/// TS 中允许的官方 marketplace 名称。
const OFFICIAL_MARKETPLACE_NAMES: &[&str] = &[
    "poem-code-marketplace",
    "poem-code-plugins",
    "poem-plugins-official",
    "poemai-marketplace",
    "poemai-plugins",
    "agent-skills",
    "life-sciences",
    "knowledge-work-plugins",
];

/// 近似 TS BLOCKED_OFFICIAL_NAME_PATTERN 的 ASCII 名称检查。
fn is_blocked_official_marketplace_name(normalized_name: &str) -> bool {
    if OFFICIAL_MARKETPLACE_NAMES.contains(&normalized_name) {
        return false;
    }
    let compact = normalized_name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>();
    (compact.contains("officialpoem") || compact.contains("poemofficial"))
        || ((normalized_name.starts_with("poemai") || normalized_name.starts_with("poem"))
            && (compact.contains("marketplace")
                || compact.contains("plugins")
                || compact.contains("official")))
}

/// 校验插件名称。
fn validate_plugin_name(path: &str, value: &Value) -> Result<(), String> {
    let name = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if name.is_empty() {
        return Err(format!("Plugin name at {path} cannot be empty"));
    }
    if name.contains(' ') {
        return Err(format!("Plugin name at {path} cannot contain spaces"));
    }
    Ok(())
}

/// 校验 npm package 名称。
fn validate_npm_package_name(path: &str, value: &Value) -> Result<(), String> {
    let name = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if name.contains("..") || name.contains("//") {
        return Err(format!(
            "Package name at {path} cannot contain path traversal patterns"
        ));
    }
    let valid_regular = validate_npm_package_segment(name);
    let valid_scoped = name
        .strip_prefix('@')
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(scope, package)| {
            validate_npm_package_segment(scope) && validate_npm_package_segment(package)
        });
    if valid_regular || valid_scoped {
        Ok(())
    } else {
        Err(format!("Invalid npm package name format at {path}"))
    }
}

/// 校验 npm 包名片段。
fn validate_npm_package_segment(segment: &str) -> bool {
    let mut characters = segment.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first.is_ascii_digit())
        && characters.all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '.' | '_')
        })
}

/// 校验插件 package 或 npm 支持的 locator。
fn validate_plugin_package_or_locator(path: &str, value: &Value) -> Result<(), String> {
    validate_string(path, value)
}

/// 校验 Git SHA。
fn validate_git_sha(path: &str, value: &Value) -> Result<(), String> {
    let sha = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    if sha.len() == 40
        && sha
            .chars()
            .all(|character| matches!(character, 'a'..='f' | '0'..='9'))
    {
        Ok(())
    } else {
        Err(format!(
            "Invalid git SHA at {path}. Must be a full 40-character lowercase git commit SHA"
        ))
    }
}

/// 校验 URL 字符串。
fn validate_url_string(path: &str, value: &Value) -> Result<(), String> {
    let url = value
        .as_str()
        .ok_or_else(|| format!("Expected string at {path}"))?;
    let remainder = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| format!("Expected URL at {path}"))?;
    let host = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() || host.contains(char::is_whitespace) {
        Err(format!("Expected URL at {path}"))
    } else {
        Ok(())
    }
}

/// 校验 hooks 配置。
///
/// TS `HooksSchema` 是 hook 事件名到 matcher 数组的 partial record。
fn validate_hooks(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at hooks".to_string())?;
    for (event, matchers) in object {
        if !HOOK_EVENTS.contains(&event.as_str()) {
            return Err(format!("Invalid hook event at hooks.{event}"));
        }
        let matchers = matchers
            .as_array()
            .ok_or_else(|| format!("Expected array at hooks.{event}"))?;
        for (matcher_index, matcher) in matchers.iter().enumerate() {
            let matcher_path = format!("hooks.{event}.{matcher_index}");
            validate_hook_matcher(&matcher_path, matcher)?;
        }
    }
    Ok(())
}

/// TS SDK 暴露的 hook 事件名。
const HOOK_EVENTS: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "UserPromptSubmit",
    "SessionStart",
    "SessionEnd",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
    "PermissionRequest",
    "PermissionDenied",
    "Setup",
    "TeammateIdle",
    "TaskCreated",
    "TaskCompleted",
    "Elicitation",
    "ElicitationResult",
    "ConfigChange",
    "WorktreeCreate",
    "WorktreeRemove",
    "InstructionsLoaded",
    "CwdChanged",
    "FileChanged",
];

/// 校验单个 hook matcher。
fn validate_hook_matcher(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    if let Some(matcher) = object.get("matcher") {
        validate_string(&format!("{path}.matcher"), matcher)?;
    }
    let hooks = object
        .get("hooks")
        .ok_or_else(|| format!("Missing required field at {path}.hooks"))?;
    let hooks = hooks
        .as_array()
        .ok_or_else(|| format!("Expected array at {path}.hooks"))?;
    for (hook_index, hook) in hooks.iter().enumerate() {
        validate_hook_command(&format!("{path}.hooks.{hook_index}"), hook)?;
    }
    Ok(())
}

/// 校验持久化 hook 命令。
fn validate_hook_command(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    let hook_type = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Expected string at {path}.type"))?;
    match hook_type {
        "command" => validate_string(
            &format!("{path}.command"),
            required_field(path, object, "command")?,
        )?,
        "prompt" | "agent" => validate_string(
            &format!("{path}.prompt"),
            required_field(path, object, "prompt")?,
        )?,
        "http" => validate_string(&format!("{path}.url"), required_field(path, object, "url")?)?,
        _ => {
            return Err(format!(
                "Invalid value at {path}.type. Expected one of: command | prompt | http | agent"
            ));
        }
    }
    if let Some(condition) = object.get("if") {
        validate_string(&format!("{path}.if"), condition)?;
    }
    if let Some(timeout) = object.get("timeout") {
        validate_positive_number(&format!("{path}.timeout"), timeout)?;
    }
    if let Some(model) = object.get("model") {
        validate_string(&format!("{path}.model"), model)?;
    }
    if let Some(status_message) = object.get("statusMessage") {
        validate_string(&format!("{path}.statusMessage"), status_message)?;
    }
    if let Some(once) = object.get("once") {
        validate_bool(&format!("{path}.once"), once)?;
    }
    if let Some(async_value) = object.get("async") {
        validate_bool(&format!("{path}.async"), async_value)?;
    }
    if let Some(async_rewake) = object.get("asyncRewake") {
        validate_bool(&format!("{path}.asyncRewake"), async_rewake)?;
    }
    if let Some(shell) = object.get("shell") {
        validate_enum(&format!("{path}.shell"), shell, &["bash", "powershell"])?;
    }
    if let Some(headers) = object.get("headers") {
        validate_string_record(&format!("{path}.headers"), headers)?;
    }
    validate_optional_string_array(
        &format!("{path}.allowedEnvVars"),
        object.get("allowedEnvVars"),
    )
}

/// 读取必填字段。
fn required_field<'a>(
    path: &str,
    object: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, String> {
    object
        .get(field)
        .ok_or_else(|| format!("Missing required field at {path}.{field}"))
}

/// 校验正数。
fn validate_positive_number(path: &str, value: &Value) -> Result<(), String> {
    let number = value
        .as_f64()
        .ok_or_else(|| format!("Expected number at {path}"))?;
    if number > 0.0 {
        Ok(())
    } else {
        Err(format!("Number at {path} must be greater than 0"))
    }
}

/// 校验正整数。
fn validate_positive_integer(path: &str, value: &Value) -> Result<(), String> {
    let number = value
        .as_i64()
        .ok_or_else(|| format!("Expected integer at {path}"))?;
    if number > 0 {
        Ok(())
    } else {
        Err(format!("Number at {path} must be greater than 0"))
    }
}

/// 校验 sandbox 配置中已公开的稳定字段。
fn validate_sandbox(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at sandbox".to_string())?;
    for key in [
        "enabled",
        "failIfUnavailable",
        "autoAllowBashIfSandboxed",
        "allowUnsandboxedCommands",
        "enableWeakerNestedSandbox",
        "enableWeakerNetworkIsolation",
    ] {
        if let Some(item) = object.get(key) {
            validate_bool(&format!("sandbox.{key}"), item)?;
        }
    }
    validate_optional_string_array("sandbox.excludedCommands", object.get("excludedCommands"))?;
    if let Some(network) = object.get("network") {
        validate_sandbox_network(network)?;
    }
    if let Some(filesystem) = object.get("filesystem") {
        validate_sandbox_filesystem(filesystem)?;
    }
    if let Some(ignore_violations) = object.get("ignoreViolations") {
        validate_string_array_record("sandbox.ignoreViolations", ignore_violations)?;
    }
    if let Some(ripgrep) = object.get("ripgrep") {
        let ripgrep = ripgrep
            .as_object()
            .ok_or_else(|| "Expected object at sandbox.ripgrep".to_string())?;
        validate_string(
            "sandbox.ripgrep.command",
            ripgrep.get("command").unwrap_or(&Value::Null),
        )?;
        validate_optional_string_array("sandbox.ripgrep.args", ripgrep.get("args"))?;
    }
    Ok(())
}

/// 校验 sandbox network 配置。
fn validate_sandbox_network(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at sandbox.network".to_string())?;
    validate_optional_string_array(
        "sandbox.network.allowedDomains",
        object.get("allowedDomains"),
    )?;
    validate_optional_string_array(
        "sandbox.network.allowUnixSockets",
        object.get("allowUnixSockets"),
    )?;
    for key in [
        "allowManagedDomainsOnly",
        "allowAllUnixSockets",
        "allowLocalBinding",
    ] {
        if let Some(item) = object.get(key) {
            validate_bool(&format!("sandbox.network.{key}"), item)?;
        }
    }
    for key in ["httpProxyPort", "socksProxyPort"] {
        if let Some(item) = object.get(key) {
            validate_nonnegative_integer(&format!("sandbox.network.{key}"), item)?;
        }
    }
    Ok(())
}

/// 校验 sandbox filesystem 配置。
fn validate_sandbox_filesystem(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at sandbox.filesystem".to_string())?;
    for key in ["allowWrite", "denyWrite", "denyRead", "allowRead"] {
        validate_optional_string_array(&format!("sandbox.filesystem.{key}"), object.get(key))?;
    }
    if let Some(item) = object.get("allowManagedReadPathsOnly") {
        validate_bool("sandbox.filesystem.allowManagedReadPathsOnly", item)?;
    }
    Ok(())
}

/// 校验字符串数组字典。
fn validate_string_array_record(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for (key, item) in object {
        validate_string_array(&format!("{path}.{key}"), item)?;
    }
    Ok(())
}

/// 校验 pluginConfigs。
fn validate_plugin_configs(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at pluginConfigs".to_string())?;
    for (plugin_id, config) in object {
        let config_path = format!("pluginConfigs.{plugin_id}");
        let config = config
            .as_object()
            .ok_or_else(|| format!("Expected object at {config_path}"))?;
        if let Some(options) = config.get("options") {
            validate_plugin_options(&format!("{config_path}.options"), options)?;
        }
        if let Some(mcp_servers) = config.get("mcpServers") {
            validate_plugin_mcp_servers(&format!("{config_path}.mcpServers"), mcp_servers)?;
        }
    }
    Ok(())
}

/// 校验插件 options 配置。
fn validate_plugin_options(path: &str, value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for (key, item) in object {
        validate_plugin_config_value(&format!("{path}.{key}"), item)?;
    }
    Ok(())
}

/// 校验插件 MCP server 配置。
fn validate_plugin_mcp_servers(path: &str, value: &Value) -> Result<(), String> {
    let servers = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    for (server_name, server_config) in servers {
        let server_config = server_config
            .as_object()
            .ok_or_else(|| format!("Expected object at {path}.{server_name}"))?;
        for (key, item) in server_config {
            validate_plugin_config_value(&format!("{path}.{server_name}.{key}"), item)?;
        }
    }
    Ok(())
}

/// 校验 allowedChannelPlugins。
fn validate_allowed_channel_plugins(value: &Value) -> Result<(), String> {
    let array = value
        .as_array()
        .ok_or_else(|| "Expected array at allowedChannelPlugins".to_string())?;
    for (index, item) in array.iter().enumerate() {
        let path = format!("allowedChannelPlugins.{index}");
        let object = item
            .as_object()
            .ok_or_else(|| format!("Expected object at {path}"))?;
        validate_string(
            &format!("{path}.marketplace"),
            object.get("marketplace").unwrap_or(&Value::Null),
        )?;
        validate_string(
            &format!("{path}.plugin"),
            object.get("plugin").unwrap_or(&Value::Null),
        )?;
    }
    Ok(())
}

/// 校验 autoMode 分类规则配置。
fn validate_auto_mode(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Expected object at autoMode".to_string())?;
    for key in ["allow", "soft_deny", "deny", "environment"] {
        validate_optional_string_array(&format!("autoMode.{key}"), object.get(key))?;
    }
    Ok(())
}

/// 校验 sshConfigs。
fn validate_ssh_configs(value: &Value) -> Result<(), String> {
    let array = value
        .as_array()
        .ok_or_else(|| "Expected array at sshConfigs".to_string())?;
    for (index, item) in array.iter().enumerate() {
        let path = format!("sshConfigs.{index}");
        let object = item
            .as_object()
            .ok_or_else(|| format!("Expected object at {path}"))?;
        for key in ["id", "name", "sshHost"] {
            validate_string(
                &format!("{path}.{key}"),
                object.get(key).unwrap_or(&Value::Null),
            )?;
        }
        if let Some(port) = object.get("sshPort") {
            validate_nonnegative_integer(&format!("{path}.sshPort"), port)?;
        }
        if let Some(identity_file) = object.get("sshIdentityFile") {
            validate_string(&format!("{path}.sshIdentityFile"), identity_file)?;
        }
        if let Some(start_directory) = object.get("startDirectory") {
            validate_string(&format!("{path}.startDirectory"), start_directory)?;
        }
    }
    Ok(())
}

/// 左单弯引号。
const LEFT_SINGLE_CURLY_QUOTE: char = '‘';
/// 右单弯引号。
const RIGHT_SINGLE_CURLY_QUOTE: char = '’';
/// 左双弯引号。
const LEFT_DOUBLE_CURLY_QUOTE: char = '“';
/// 右双弯引号。
const RIGHT_DOUBLE_CURLY_QUOTE: char = '”';

/// 编辑字符串归一化结果。
///
/// 结果保存可能经过 TS desanitize 映射后的旧文本和新文本。
#[derive(Debug, Clone, PartialEq, Eq)]
struct NormalizedEditStrings {
    /// 用于匹配文件的旧文本。
    old_text: String,
    /// 用于写入文件的新文本。
    new_text: String,
}

/// TS FileEditTool 的反脱敏映射表。
///
/// 模型可能只能输出被 API 脱敏后的占位符；编辑前需要还原为真实标签文本。
const DESANITIZATIONS: &[(&str, &str)] = &[
    ("<fnr>", "<function_results>"),
    ("<n>", "<name>"),
    ("</n>", "</name>"),
    ("<o>", "<output>"),
    ("</o>", "</output>"),
    ("<e>", "<error>"),
    ("</e>", "</error>"),
    ("<s>", "<system>"),
    ("</s>", "</system>"),
    ("<r>", "<result>"),
    ("</r>", "</result>"),
    ("< META_START >", "<META_START>"),
    ("< META_END >", "<META_END>"),
    ("< EOT >", "<EOT>"),
    ("< META >", "<META>"),
    ("< SOS >", "<SOS>"),
    ("\n\nH:", "\n\nHuman:"),
    ("\n\nA:", "\n\nAssistant:"),
];

/// 按 TS `normalizeFileEditInput` 的关键规则归一化编辑字符串。
///
/// `file_content` 是当前文件内容；`old_text` 和 `new_text` 是模型输入。
/// 如果旧文本无法直接匹配文件，会尝试 desanitize 旧文本，并把相同替换应用到新文本。
fn normalize_edit_strings(
    file_content: &str,
    old_text: &str,
    new_text: &str,
    is_markdown: bool,
) -> NormalizedEditStrings {
    let normalized_new_text = if is_markdown {
        new_text.to_string()
    } else {
        strip_trailing_whitespace(new_text)
    };
    if file_content.contains(old_text) {
        return NormalizedEditStrings {
            old_text: old_text.to_string(),
            new_text: normalized_new_text,
        };
    }
    let (desanitized_old_text, applied_replacements) = desanitize_match_string(old_text);
    if file_content.contains(&desanitized_old_text) {
        let mut desanitized_new_text = normalized_new_text;
        for (from, to) in applied_replacements {
            desanitized_new_text = desanitized_new_text.replace(from, to);
        }
        return NormalizedEditStrings {
            old_text: desanitized_old_text,
            new_text: desanitized_new_text,
        };
    }
    NormalizedEditStrings {
        old_text: old_text.to_string(),
        new_text: normalized_new_text,
    }
}

/// 判断路径是否是 Markdown 文件。
///
/// `path` 是规范化后的目标路径；返回值对齐 TS 的 `/\.(md|mdx)$/i`。
fn is_markdown_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("mdx")
        })
}

/// 去除每行尾随空白，同时保留原始换行符。
///
/// `source` 是新文本；返回值对齐 TS `stripTrailingWhitespace`，支持 LF、CRLF 和 CR。
fn strip_trailing_whitespace(source: &str) -> String {
    let mut result = String::new();
    let mut line = String::new();
    let mut chars = source.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                result.push_str(line.trim_end());
                line.clear();
                result.push('\r');
                if chars.peek().is_some_and(|next| *next == '\n') {
                    chars.next();
                    result.push('\n');
                }
            }
            '\n' => {
                result.push_str(line.trim_end());
                line.clear();
                result.push('\n');
            }
            other => line.push(other),
        }
    }
    result.push_str(line.trim_end());
    result
}

/// 对匹配字符串执行 TS desanitize 替换。
///
/// `match_string` 是模型给出的旧文本；返回值包含替换后的文本以及实际发生过的替换规则。
fn desanitize_match_string(match_string: &str) -> (String, Vec<(&'static str, &'static str)>) {
    let mut result = match_string.to_string();
    let mut applied_replacements = Vec::new();
    for (from, to) in DESANITIZATIONS {
        let before_replace = result.clone();
        result = result.replace(from, to);
        if before_replace != result {
            applied_replacements.push((*from, *to));
        }
    }
    (result, applied_replacements)
}

/// 将弯引号归一化为直引号。
///
/// `source` 是待匹配文本；返回值用于模拟 TS `normalizeQuotes`。
fn normalize_quotes(source: &str) -> String {
    source
        .chars()
        .map(|character| match character {
            LEFT_SINGLE_CURLY_QUOTE | RIGHT_SINGLE_CURLY_QUOTE => '\'',
            LEFT_DOUBLE_CURLY_QUOTE | RIGHT_DOUBLE_CURLY_QUOTE => '"',
            other => other,
        })
        .collect()
}

/// 查找文件中实际匹配的旧文本。
///
/// `file_content` 是文件内容；`search_string` 是模型给出的旧文本。
/// 返回值优先使用精确匹配，否则使用弯/直引号归一化后的匹配位置。
fn find_actual_string(file_content: &str, search_string: &str) -> Option<String> {
    if file_content.contains(search_string) {
        return Some(search_string.to_string());
    }
    let normalized_file = normalize_quotes(file_content);
    let normalized_search = normalize_quotes(search_string);
    let search_index = normalized_file.find(&normalized_search)?;
    let character_start = normalized_file[..search_index].chars().count();
    let actual = file_content
        .chars()
        .skip(character_start)
        .take(search_string.chars().count())
        .collect::<String>();
    Some(actual)
}

/// 按文件中实际旧文本的弯引号风格改写新文本。
///
/// `old_string` 是模型传入旧文本；`actual_old_string` 是文件中的实际文本；
/// `new_string` 是模型传入新文本。返回值用于实际写盘。
fn preserve_quote_style(old_string: &str, actual_old_string: &str, new_string: &str) -> String {
    if old_string == actual_old_string {
        return new_string.to_string();
    }
    let has_double_quotes = actual_old_string.contains(LEFT_DOUBLE_CURLY_QUOTE)
        || actual_old_string.contains(RIGHT_DOUBLE_CURLY_QUOTE);
    let has_single_quotes = actual_old_string.contains(LEFT_SINGLE_CURLY_QUOTE)
        || actual_old_string.contains(RIGHT_SINGLE_CURLY_QUOTE);
    let mut result = new_string.to_string();
    if has_double_quotes {
        result = apply_curly_double_quotes(&result);
    }
    if has_single_quotes {
        result = apply_curly_single_quotes(&result);
    }
    result
}

/// 判断引号是否处于开引号上下文。
///
/// `characters` 是字符串字符数组；`index` 是当前引号位置。
fn is_opening_context(characters: &[char], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    matches!(
        characters[index - 1],
        ' ' | '\t' | '\n' | '\r' | '(' | '[' | '{' | '\u{2014}' | '\u{2013}'
    )
}

/// 将直双引号转换为左右双弯引号。
///
/// `source` 是新文本；返回值保留非双引号字符。
fn apply_curly_double_quotes(source: &str) -> String {
    let characters = source.chars().collect::<Vec<_>>();
    let mut result = String::new();
    for (index, character) in characters.iter().copied().enumerate() {
        if character == '"' {
            result.push(if is_opening_context(&characters, index) {
                LEFT_DOUBLE_CURLY_QUOTE
            } else {
                RIGHT_DOUBLE_CURLY_QUOTE
            });
        } else {
            result.push(character);
        }
    }
    result
}

/// 将直单引号转换为左右单弯引号。
///
/// `source` 是新文本；字母之间的撇号按 TS 规则视为缩写，使用右单弯引号。
fn apply_curly_single_quotes(source: &str) -> String {
    let characters = source.chars().collect::<Vec<_>>();
    let mut result = String::new();
    for (index, character) in characters.iter().copied().enumerate() {
        if character == '\'' {
            let previous_is_letter = index
                .checked_sub(1)
                .and_then(|previous| characters.get(previous))
                .is_some_and(|previous| previous.is_alphabetic());
            let next_is_letter = characters
                .get(index + 1)
                .is_some_and(|next| next.is_alphabetic());
            if previous_is_letter && next_is_letter {
                result.push(RIGHT_SINGLE_CURLY_QUOTE);
            } else {
                result.push(if is_opening_context(&characters, index) {
                    LEFT_SINGLE_CURLY_QUOTE
                } else {
                    RIGHT_SINGLE_CURLY_QUOTE
                });
            }
        } else {
            result.push(character);
        }
    }
    result
}

/// 应用单次编辑并对齐 TS 删除文本时的尾随换行处理。
///
/// `content` 是原始内容；`old_string` 是实际旧文本；`new_string` 是实际新文本；
/// `replace_all` 控制替换一次还是全部替换。
fn apply_edit_to_file(
    content: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> String {
    let effective_old_string = if new_string.is_empty()
        && !old_string.ends_with('\n')
        && content.contains(&format!("{old_string}\n"))
    {
        format!("{old_string}\n")
    } else {
        old_string.to_string()
    };
    if replace_all {
        content.replace(&effective_old_string, new_string)
    } else {
        content.replacen(&effective_old_string, new_string, 1)
    }
}

/// 已应用补丁 delta 追踪，用于原子操作。
///
/// 追踪精确/非精确文件变更并提供回滚能力。
/// 用于向文件应用补丁时部分失败需要恢复的场景。
#[derive(Debug, Clone)]
pub struct AppliedPatchDelta {
    /// 精确匹配的变更（旧文本按指定内容找到）。
    pub exact: Vec<FileChange>,
    /// 非精确匹配的变更（旧文本需要规范化）。
    pub inexact: Vec<FileChange>,
    /// 待处理的变更（已写入但尚未被用户确认）。
    pub pending: Vec<FileChange>,
    /// 用于回滚的原始文件内容。
    original_contents: HashMap<PathBuf, String>,
}

use std::collections::HashMap;

/// 单个文件变更记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// 文件路径。
    pub path: PathBuf,
    /// 被替换的原始文本。
    pub old_text: String,
    /// 写入的新文本。
    pub new_text: String,
    /// 是否为精确匹配。
    pub is_exact: bool,
    /// 变更时间戳。
    pub timestamp: std::time::Instant,
}

impl FileChange {
    /// 创建新的文件变更记录。
    pub fn new(path: PathBuf, old_text: String, new_text: String, is_exact: bool) -> Self {
        Self {
            path,
            old_text,
            new_text,
            is_exact,
            timestamp: std::time::Instant::now(),
        }
    }
}

impl AppliedPatchDelta {
    /// 创建新的空 delta。
    pub fn new() -> Self {
        Self {
            exact: Vec::new(),
            inexact: Vec::new(),
            pending: Vec::new(),
            original_contents: HashMap::new(),
        }
    }

    /// 记录文件修改前的原始内容。
    pub fn record_original(&mut self, path: &Path, content: &str) {
        self.original_contents
            .insert(path.to_path_buf(), content.to_string());
    }

    /// 添加精确匹配变更。
    pub fn add_exact(&mut self, change: FileChange) {
        self.exact.push(change);
    }

    /// 添加非精确匹配变更。
    pub fn add_inexact(&mut self, change: FileChange) {
        self.inexact.push(change);
    }

    /// 添加待处理变更（已写入但未确认）。
    pub fn add_pending(&mut self, change: FileChange) {
        self.pending.push(change);
    }

    /// 检查是否有待处理变更。
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// 获取变更总数。
    pub fn total_changes(&self) -> usize {
        self.exact.len() + self.inexact.len() + self.pending.len()
    }

    /// 回滚所有待处理变更。
    ///
    /// 将文件恢复到原始状态（任何修改之前）。
    /// 如果任何文件回滚失败则返回错误。
    pub fn rollback(&self) -> Result<(), FileToolError> {
        let mut errors = Vec::new();

        // 首先回滚待处理的更改（按反向顺序）
        for change in self.pending.iter().rev() {
            if let Err(e) = self.rollback_change(change) {
                errors.push(format!("{}: {}", change.path.display(), e));
            }
        }

        // Rollback exact/inexact changes
        for change in self.exact.iter().rev().chain(self.inexact.iter().rev()) {
            if let Err(e) = self.rollback_change(change) {
                errors.push(format!("{}: {}", change.path.display(), e));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(FileToolError::Io {
                context: format!("Rollback partially failed: {}", errors.join(", ")),
                source: std::io::Error::new(std::io::ErrorKind::Other, "rollback failed"),
            })
        }
    }

    /// 回滚单个变更。
    fn rollback_change(&self, change: &FileChange) -> Result<(), String> {
        // 尝试从记录的原始内容恢复
        if let Some(original) = self.original_contents.get(&change.path) {
            std::fs::write(&change.path, original).map_err(|e| format!("Write failed: {}", e))?;
            return Ok(());
        }

        // Fallback: try to reverse the change
        let current =
            std::fs::read_to_string(&change.path).map_err(|e| format!("Read failed: {}", e))?;

        let restored = current.replace(&change.new_text, &change.old_text);
        std::fs::write(&change.path, restored).map_err(|e| format!("Write failed: {}", e))?;

        Ok(())
    }

    /// 提交待处理变更（移至精确/非精确）。
    pub fn commit_pending(&mut self) {
        for change in self.pending.drain(..) {
            if change.is_exact {
                self.exact.push(change);
            } else {
                self.inexact.push(change);
            }
        }
    }

    /// 清除所有已追踪变更。
    pub fn clear(&mut self) {
        self.exact.clear();
        self.inexact.clear();
        self.pending.clear();
        self.original_contents.clear();
    }

    /// 获取 delta 状态摘要。
    pub fn summary(&self) -> DeltaSummary {
        DeltaSummary {
            exact_count: self.exact.len(),
            inexact_count: self.inexact.len(),
            pending_count: self.pending.len(),
            files_affected: self.files_affected(),
        }
    }

    /// 获取受变更影响的唯一文件数。
    fn files_affected(&self) -> usize {
        let mut files = BTreeSet::new();
        for change in &self.exact {
            files.insert(change.path.clone());
        }
        for change in &self.inexact {
            files.insert(change.path.clone());
        }
        for change in &self.pending {
            files.insert(change.path.clone());
        }
        files.len()
    }
}

impl Default for AppliedPatchDelta {
    fn default() -> Self {
        Self::new()
    }
}

/// Delta 状态摘要。
#[derive(Debug, Clone)]
pub struct DeltaSummary {
    /// 精确匹配数。
    pub exact_count: usize,
    /// 非精确匹配数。
    pub inexact_count: usize,
    /// 待处理变更数。
    pub pending_count: usize,
    /// 受影响的唯一文件数。
    pub files_affected: usize,
}

#[cfg(test)]
mod tests {
    use super::{FileEditRequest, FileEditTool, FileMultiEditItem, FileMultiEditRequest};
    use crate::{
        FileReadRequest, FileReadTool, FileToolError, FileToolInternalPathContext,
        FileWriteRequest, FileWriteTool,
    };
    use poem_permission::{EditableInternalPathContext, PathGuard};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 创建测试根目录。
    fn test_root() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-file-tools-test-{nonce}"));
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

    /// 校验写入、读取和编辑完整链路。
    #[test]
    fn write_read_edit_roundtrip() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("a.txt");
        FileWriteTool::new(guard.clone())
            .write(FileWriteRequest::overwrite(
                path.clone(),
                "hello world".to_string(),
            ))
            .unwrap();
        let read = FileReadTool::new(guard.clone())
            .read(FileReadRequest::simple(path.clone()))
            .unwrap();
        assert_eq!(read.raw_content, "hello world");
        assert!(read.content.contains("hello world"));
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "world".to_string(),
                new_text: "PoemAI".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "hello PoemAI");
    }

    /// 校验默认无 internal context 时仍按原 PathGuard 拒绝工作区外编辑。
    #[test]
    fn edit_internal_path_without_context_still_requires_guard_root() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let path = internal.join("plans").join("current.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old").unwrap();

        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "old".to_string(),
            new_text: "new".to_string(),
            replace_all: false,
        });

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }

    /// 校验有 editable internal context 时，对齐 TS 允许编辑当前 session plan 文件。
    #[test]
    fn edit_internal_plan_path_with_context_bypasses_workspace_guard_like_ts() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let path = internal.join("plans").join("current.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old plan").unwrap();
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            session_plan_path: Some(path.display().to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileEditTool::new(guard)
            .with_internal_path_context(context)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "new".to_string(),
                replace_all: false,
            })
            .unwrap();

        assert_eq!(result.path, path);
        assert_eq!(fs::read_to_string(&result.path).unwrap(), "new plan");
    }

    /// 校验 MultiEdit 同样使用 editable internal context。
    #[test]
    fn multi_edit_internal_scratchpad_path_with_context_bypasses_workspace_guard_like_ts() {
        let workspace = test_root();
        let internal = test_root();
        let guard = PathGuard::new([workspace]).unwrap();
        let scratchpad_dir = internal.join("scratchpad");
        let path = scratchpad_dir.join("note.md");
        fs::create_dir_all(&scratchpad_dir).unwrap();
        fs::write(&path, "alpha beta").unwrap();
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            scratchpad_dir: Some(scratchpad_dir.display().to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileEditTool::new(guard)
            .with_internal_path_context(context)
            .multi_edit(FileMultiEditRequest {
                path: path.clone(),
                edits: vec![
                    FileMultiEditItem {
                        old_text: "alpha".to_string(),
                        new_text: "one".to_string(),
                        replace_all: false,
                    },
                    FileMultiEditItem {
                        old_text: "beta".to_string(),
                        new_text: "two".to_string(),
                        replace_all: false,
                    },
                ],
            })
            .unwrap();

        assert_eq!(result.path, path);
        assert_eq!(fs::read_to_string(&result.path).unwrap(), "one two");
    }

    /// 校验 editable internal context 使用目录边界判断，不允许 plan sibling 前缀绕过。
    #[test]
    fn edit_internal_path_context_rejects_prefix_sibling_bypass() {
        let workspace = test_root();
        let internal = test_root();
        let plans_dir = internal.join("plans");
        let path = internal.join("plans-evil").join("current.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old").unwrap();
        let guard = PathGuard::new([workspace]).unwrap();
        let context = FileToolInternalPathContext::editable(EditableInternalPathContext {
            plans_dir: Some(plans_dir.display().to_string()),
            plan_slug: Some("current".to_string()),
            ..EditableInternalPathContext::default()
        });

        let result = FileEditTool::new(guard)
            .with_internal_path_context(context)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "new".to_string(),
                replace_all: false,
            });

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }

    /// 校验重复匹配会拒绝编辑。
    #[test]
    fn edit_rejects_multiple_matches() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "same same").unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path,
            old_text: "same".to_string(),
            new_text: "diff".to_string(),
            replace_all: false,
        });
        assert!(matches!(
            result,
            Err(FileToolError::NonUniqueMatch { count: 2 })
        ));
    }

    /// 校验 replace_all 替换所有匹配项。
    #[test]
    fn edit_replace_all() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "same same same").unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "same".to_string(),
                new_text: "diff".to_string(),
                replace_all: true,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "diff diff diff");
    }

    /// 校验 Edit 对齐 TS：UTF-16LE BOM 文件可编辑，并按原编码和 CRLF 风格写回。
    #[test]
    fn edit_preserves_utf16le_encoding_and_crlf_line_endings() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("utf16.txt");
        fs::write(&path, utf16le_bom_bytes("alpha\r\nold\r\nomega")).unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "new".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.original_content, "alpha\nold\nomega");
        assert_eq!(result.updated_content, "alpha\nnew\nomega");
        let bytes = fs::read(&path).unwrap();
        assert_eq!(decode_utf16le_bom_for_test(&bytes), "alpha\r\nnew\r\nomega");
    }

    /// 校验 replace_all 在无匹配时返回错误。
    #[test]
    fn edit_replace_all_no_match() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "hello world").unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path,
            old_text: "missing".to_string(),
            new_text: "found".to_string(),
            replace_all: true,
        });
        assert!(matches!(
            result,
            Err(FileToolError::NonUniqueMatch { count: 0 })
        ));
    }

    /// 校验空 old_text 可以创建不存在的文件。
    #[test]
    fn edit_empty_old_text_creates_missing_file() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("new").join("a.txt");
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: String::new(),
                new_text: "created".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "created");
    }

    /// 校验空 old_text 可以写入空文件。
    #[test]
    fn edit_empty_old_text_writes_empty_file() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("empty.txt");
        fs::write(&path, "").unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: String::new(),
                new_text: "filled".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "filled");
    }

    /// 校验空 old_text 不允许覆盖已有非空文件。
    #[test]
    fn edit_empty_old_text_rejects_nonempty_file() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("exists.txt");
        fs::write(&path, "existing").unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: String::new(),
            new_text: "replace".to_string(),
            replace_all: false,
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "existing");
    }

    /// 校验 Jupyter notebook 必须由 NotebookEdit 处理。
    #[test]
    fn edit_rejects_notebook_file() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("a.ipynb");
        fs::write(&path, "{}").unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path,
            old_text: "{}".to_string(),
            new_text: "[]".to_string(),
            replace_all: false,
        });
        assert!(matches!(
            result,
            Err(FileToolError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::InvalidInput
                    && source.to_string() == "notebook requires NotebookEdit"
        ));
    }

    /// 校验 old_text 与 new_text 完全相同会被拒绝。
    #[test]
    fn edit_rejects_noop_replacement() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("same.txt");
        fs::write(&path, "same").unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path,
            old_text: "same".to_string(),
            new_text: "same".to_string(),
            replace_all: false,
        });
        assert!(matches!(
            result,
            Err(FileToolError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::InvalidInput
                    && source.to_string() == "old_text equals new_text"
        ));
    }

    /// 校验 Edit 对齐 TS：超大文件在整文件读入内存前被拒绝。
    #[test]
    fn edit_rejects_files_larger_than_ts_limit() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("huge.txt");
        let file = fs::File::create(&path).unwrap();
        file.set_len(super::MAX_EDIT_FILE_SIZE_BYTES + 1).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path,
            old_text: "old".to_string(),
            new_text: "new".to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("文件过大"));
        assert!(error.contains("最大可编辑文件大小"));
    }

    /// 校验直引号旧文本可以匹配文件中的弯引号，并保留新文本引号风格。
    #[test]
    fn edit_normalizes_and_preserves_curly_quotes() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("quotes.txt");
        fs::write(&path, "say “hello” and it’s fine").unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "\"hello\"".to_string(),
                new_text: "\"goodbye\"".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.actual_old_text, "“hello”");
        assert_eq!(result.actual_new_text, "“goodbye”");
        assert_eq!(result.normalized_new_text, "\"goodbye\"");
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "say “goodbye” and it’s fine"
        );
    }

    /// 校验删除整行文本时对齐 TS：old_text 未包含换行时一并删除尾随换行。
    #[test]
    fn edit_deleting_line_strips_trailing_newline() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("delete-line.txt");
        fs::write(&path, "before\nremove me\nafter\n").unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "remove me".to_string(),
                new_text: String::new(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "before\nafter\n");
    }

    /// 校验 TS desanitize 映射：旧文本占位符匹配真实标签，新文本同步反脱敏。
    #[test]
    fn edit_desanitizes_placeholder_tags() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("tags.txt");
        fs::write(&path, "<name>old</name>").unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "<n>old</n>".to_string(),
                new_text: "<n>new</n>".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.actual_old_text, "<name>old</name>");
        assert_eq!(result.actual_new_text, "<name>new</name>");
        assert_eq!(result.normalized_new_text, "<name>new</name>");
        assert_eq!(fs::read_to_string(path).unwrap(), "<name>new</name>");
    }

    /// 校验 TS desanitize 映射：对话缩写占位符可以匹配完整 Human/Assistant 文本。
    #[test]
    fn edit_desanitizes_conversation_prefixes() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("conversation.txt");
        fs::write(&path, "log\n\nHuman: hello\n\nAssistant: hi").unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "\n\nH: hello".to_string(),
                new_text: "\n\nA: replaced".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.actual_old_text, "\n\nHuman: hello");
        assert_eq!(result.actual_new_text, "\n\nA: replaced");
        assert_eq!(result.normalized_new_text, "\n\nA: replaced");
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "log\n\nA: replaced\n\nAssistant: hi"
        );
    }

    /// 校验非 Markdown 文件会清理 new_text 每行尾随空白并保留换行。
    #[test]
    fn edit_strips_trailing_whitespace_for_non_markdown() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("code.txt");
        fs::write(&path, "old").unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "new   \r\nnext\t \rlast  ".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.actual_new_text, "new\r\nnext\rlast");
        assert_eq!(result.normalized_new_text, "new\r\nnext\rlast");
        assert_eq!(fs::read_to_string(path).unwrap(), "new\r\nnext\rlast");
    }

    /// 校验 Markdown 文件保留尾随空白，避免破坏硬换行语义。
    #[test]
    fn edit_preserves_trailing_whitespace_for_markdown() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("doc.md");
        fs::write(&path, "old").unwrap();
        let result = FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "line  \nnext  ".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(result.actual_new_text, "line  \nnext  ");
        assert_eq!(fs::read_to_string(path).unwrap(), "line  \nnext  ");
    }

    /// 校验 settings.json 原内容合法时，Edit 不允许把它改成非法 JSON。
    #[test]
    fn edit_rejects_invalid_settings_json_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"permissions":{}}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "{}".to_string(),
            new_text: "{".to_string(),
            replace_all: false,
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"permissions":{}}"#);
    }

    /// 校验 settings.json 原内容符合 schema 子集时，Edit 不允许新增未知顶层字段。
    #[test]
    fn edit_rejects_unknown_settings_field_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"model":"poem-opus"}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""model":"poem-opus""#.to_string(),
            new_text: r#""model":"poem-opus","unknownSetting":true"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("settings.json validation failed"));
        assert!(error.contains("Unrecognized field"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"model":"poem-opus"}"#
        );
    }

    /// 校验 settings.json 原内容符合 schema 子集时，Edit 不允许写入错误枚举值。
    #[test]
    fn edit_rejects_invalid_settings_enum_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.local.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"permissions":{"defaultMode":"plan"}}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""plan""#.to_string(),
            new_text: r#""root""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("permissions.defaultMode"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"permissions":{"defaultMode":"plan"}}"#
        );
    }

    /// 校验 settings.json 原内容符合 schema 子集时，Edit 不允许写入越界数值。
    #[test]
    fn edit_rejects_invalid_settings_number_range_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"feedbackSurveyRate":0.5}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "0.5".to_string(),
            new_text: "2".to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("feedbackSurveyRate"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"feedbackSurveyRate":0.5}"#
        );
    }

    /// 校验 settings.json 原内容符合 schema 子集时，Edit 不允许写入错误嵌套类型。
    #[test]
    fn edit_rejects_invalid_settings_nested_type_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"spinnerVerbs":{"mode":"append","verbs":["Thinking"]}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""verbs":["Thinking"]"#.to_string(),
            new_text: r#""verbs":[123]"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("spinnerVerbs.verbs.0"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"spinnerVerbs":{"mode":"append","verbs":["Thinking"]}}"#
        );
    }

    /// 校验 hooks 不再只做容器外形检查，而是拒绝未知事件和缺失 hook 必填字段。
    #[test]
    fn edit_rejects_invalid_settings_hooks_schema_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"hooks":{"PreToolUse":[{"matcher":"Write","hooks":[{"type":"command","command":"echo ok"}]}]}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""command":"echo ok""#.to_string(),
            new_text: r#""statusMessage":"missing command""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("hooks.PreToolUse.0.hooks.0.command"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Write","hooks":[{"type":"command","command":"echo ok"}]}]}}"#
        );
    }

    /// 校验 MCP allow/deny 条目必须符合 TS 的三选一互斥规则。
    #[test]
    fn edit_rejects_invalid_settings_mcp_entry_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"allowedMcpServers":[{"serverName":"safe"}]}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""safe""#.to_string(),
            new_text: r#""safe","serverUrl":"https://example.com/*""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("exactly one of serverName"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"allowedMcpServers":[{"serverName":"safe"}]}"#
        );
    }

    /// 校验 pluginConfigs 内部配置值必须是 TS 允许的标量或字符串数组。
    #[test]
    fn edit_rejects_invalid_settings_plugin_config_value_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"pluginConfigs":{"formatter@local":{"options":{"enabled":true}}}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""enabled":true"#.to_string(),
            new_text: r#""enabled":{"nested":true}"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("pluginConfigs.formatter@local.options.enabled"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"pluginConfigs":{"formatter@local":{"options":{"enabled":true}}}}"#
        );
    }

    /// 校验 sshConfigs 必填字段和端口整数约束。
    #[test]
    fn edit_rejects_invalid_settings_ssh_config_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"sshConfigs":[{"id":"prod","name":"Prod","sshHost":"user@example.com","sshPort":22}]}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""sshPort":22"#.to_string(),
            new_text: r#""sshPort":"22""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("sshConfigs.0.sshPort"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"sshConfigs":[{"id":"prod","name":"Prod","sshHost":"user@example.com","sshPort":22}]}"#
        );
    }

    /// 校验 sandbox 子对象按 TS schema 校验已知字段类型。
    #[test]
    fn edit_rejects_invalid_settings_sandbox_nested_value_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"sandbox":{"enabled":true,"network":{"allowedDomains":["example.com"]}}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""allowedDomains":["example.com"]"#.to_string(),
            new_text: r#""allowedDomains":[42]"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("sandbox.network.allowedDomains.0"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"sandbox":{"enabled":true,"network":{"allowedDomains":["example.com"]}}}"#
        );
    }

    /// 校验 xaaIdp issuer 必须是 TS schema 接受的 URL。
    #[test]
    fn edit_rejects_invalid_settings_xaa_idp_issuer_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"xaaIdp":{"issuer":"https://idp.example.com","clientId":"poem-client"}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "https://idp.example.com".to_string(),
            new_text: "not-a-url".to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("xaaIdp.issuer"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"xaaIdp":{"issuer":"https://idp.example.com","clientId":"poem-client"}}"#
        );
    }

    /// 校验 xaaIdp callbackPort 必须是正整数。
    #[test]
    fn edit_rejects_invalid_settings_xaa_idp_callback_port_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"xaaIdp":{"issuer":"https://idp.example.com","clientId":"poem-client","callbackPort":39111}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "39111".to_string(),
            new_text: "0".to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("xaaIdp.callbackPort"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"xaaIdp":{"issuer":"https://idp.example.com","clientId":"poem-client","callbackPort":39111}}"#
        );
    }

    /// 校验 enabledPlugins 的值必须是布尔值或字符串数组。
    #[test]
    fn edit_rejects_invalid_settings_enabled_plugins_value_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"enabledPlugins":{"formatter@local":true}}"#).unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "true".to_string(),
            new_text: r#"{"enabled":true}"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("enabledPlugins.formatter@local"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"enabledPlugins":{"formatter@local":true}}"#
        );
    }

    /// 校验 settings 来源 marketplace 的 source.name 必须和 extraKnownMarketplaces key 一致。
    #[test]
    fn edit_rejects_invalid_settings_marketplace_name_mismatch_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"extraKnownMarketplaces":{"team-tools":{"source":{"source":"settings","name":"team-tools","plugins":[{"name":"fmt","source":{"source":"github","repo":"org/fmt"}}]}}}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""name":"team-tools""#.to_string(),
            new_text: r#""name":"other-tools""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("must match extraKnownMarketplaces key"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"extraKnownMarketplaces":{"team-tools":{"source":{"source":"settings","name":"team-tools","plugins":[{"name":"fmt","source":{"source":"github","repo":"org/fmt"}}]}}}}"#
        );
    }

    /// 校验 strictKnownMarketplaces 使用 TS MarketplaceSourceSchema 的 discriminated union。
    #[test]
    fn edit_rejects_invalid_settings_marketplace_source_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"strictKnownMarketplaces":[{"source":"github","repo":"org/marketplace"}]}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#""repo":"org/marketplace""#.to_string(),
            new_text: r#""repo":42"#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("strictKnownMarketplaces.0.repo"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"strictKnownMarketplaces":[{"source":"github","repo":"org/marketplace"}]}"#
        );
    }

    /// 校验 marketplace npm source 拒绝 TS schema 不允许的包名。
    #[test]
    fn edit_rejects_invalid_settings_marketplace_npm_package_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"blockedMarketplaces":[{"source":"npm","package":"@team/marketplace"}]}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: "@team/marketplace".to_string(),
            new_text: "../secrets".to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("blockedMarketplaces.0.package"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"blockedMarketplaces":[{"source":"npm","package":"@team/marketplace"}]}"#
        );
    }

    /// 校验 settings-sourced marketplace 不允许相对路径插件来源。
    #[test]
    fn edit_rejects_local_plugin_source_inside_settings_marketplace_when_original_is_valid() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"extraKnownMarketplaces":{"team-tools":{"source":{"source":"settings","name":"team-tools","plugins":[{"name":"fmt","source":{"source":"github","repo":"org/fmt"}}]}}}}"#,
        )
        .unwrap();
        let result = FileEditTool::new(guard).edit(FileEditRequest {
            path: path.clone(),
            old_text: r#"{"source":"github","repo":"org/fmt"}"#.to_string(),
            new_text: r#""./plugins/fmt""#.to_string(),
            replace_all: false,
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("settings-sourced marketplace"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"extraKnownMarketplaces":{"team-tools":{"source":{"source":"settings","name":"team-tools","plugins":[{"name":"fmt","source":{"source":"github","repo":"org/fmt"}}]}}}}"#
        );
    }

    /// 校验 settings.json 原内容已非法时，Edit 允许执行修复。
    #[test]
    fn edit_allows_repairing_invalid_settings_json() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.local.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{").unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "{".to_string(),
                new_text: "{}".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    /// 校验 settings.json 原内容已不符合 schema 子集时，Edit 不阻止用户继续修复。
    #[test]
    fn edit_allows_repairing_schema_invalid_settings_json() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join(".poem").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"cleanupPeriodDays":-1}"#).unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "-1".to_string(),
                new_text: "30".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"cleanupPeriodDays":30}"#
        );
    }

    /// 校验非 settings 文件不触发设置文件 JSON 对象保护。
    #[test]
    fn edit_non_settings_file_can_write_invalid_json_text() {
        let root = test_root();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = root.join("settings.json");
        fs::write(&path, "{}").unwrap();
        FileEditTool::new(guard)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "{}".to_string(),
                new_text: "{".to_string(),
                replace_all: false,
            })
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    }

    /// 校验 Edit 创建团队记忆文件时拒绝高置信 secret。
    #[test]
    fn edit_create_rejects_secret_inside_team_memory() {
        let root = test_root();
        let team_root = root.join("team");
        let guard = PathGuard::new([root.clone()]).unwrap();
        let path = team_root.join("MEMORY.md");
        let result = FileEditTool::new(guard)
            .with_team_memory_root(&team_root)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: String::new(),
                new_text: "glpat-abcdefghijklmnopqrst".to_string(),
                replace_all: false,
            });
        assert!(result.is_err());
        assert!(!path.exists());
    }

    /// 校验 Edit 修改团队记忆文件时扫描编辑后的完整内容。
    #[test]
    fn edit_update_rejects_secret_inside_team_memory() {
        let root = test_root();
        let team_root = root.join("team");
        fs::create_dir_all(&team_root).unwrap();
        let path = team_root.join("MEMORY.md");
        fs::write(&path, "old").unwrap();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let result = FileEditTool::new(guard)
            .with_team_memory_root(&team_root)
            .edit(FileEditRequest {
                path: path.clone(),
                old_text: "old".to_string(),
                new_text: "xoxb-1234567890-1234567890abcdef".to_string(),
                replace_all: false,
            });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }
}
