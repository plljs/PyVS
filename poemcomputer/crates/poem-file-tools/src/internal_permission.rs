//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：internal_permission.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_permission::{
    EditableInternalPathContext, GuardedPath, InternalPathPermission, PathGuard, PermissionError,
    ReadableInternalPathContext, check_editable_internal_path_with_context,
    check_readable_internal_path,
};
use std::path::{Path, PathBuf};

/// 文件工具内部路径豁免上下文。
///
/// TS 从会话/运行时单例获取这些路径。本 crate 保持依赖显式，
/// 使普通文件工具保留现有的仅 PathGuard 行为，
/// 除非调用方提供运行时上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileToolInternalPathContext {
    /// 只读内部路径上下文。
    pub readable: Option<ReadableInternalPathContext>,
    /// 可编辑内部路径上下文。
    pub editable: Option<EditableInternalPathContext>,
}

impl FileToolInternalPathContext {
    /// 创建仅启用读豁免的上下文。
    pub fn readable(readable: ReadableInternalPathContext) -> Self {
        Self {
            readable: Some(readable),
            editable: None,
        }
    }

    /// 创建仅启用写/编辑豁免的上下文。
    pub fn editable(editable: EditableInternalPathContext) -> Self {
        Self {
            readable: None,
            editable: Some(editable),
        }
    }

    /// 创建同时启用读和写/编辑豁免的上下文。
    pub fn read_write(
        readable: ReadableInternalPathContext,
        editable: EditableInternalPathContext,
    ) -> Self {
        Self {
            readable: Some(readable),
            editable: Some(editable),
        }
    }
}

pub(crate) fn guard_read_path(
    guard: &PathGuard,
    internal_context: Option<&FileToolInternalPathContext>,
    path: &Path,
) -> Result<GuardedPath, PermissionError> {
    match guard.guard_resolve(path) {
        Ok(guarded) => Ok(guarded),
        Err(original_error) => {
            let Some(readable_context) =
                internal_context.and_then(|context| context.readable.as_ref())
            else {
                return Err(original_error);
            };
            match check_readable_internal_path(&path_to_permission_text(path), readable_context) {
                InternalPathPermission::Allow { .. } => guard_exact_path(path),
                InternalPathPermission::Passthrough => Err(original_error),
            }
        }
    }
}

pub(crate) fn guard_editable_path(
    guard: &PathGuard,
    internal_context: Option<&FileToolInternalPathContext>,
    path: &Path,
) -> Result<GuardedPath, PermissionError> {
    match guard.guard_resolve_for_write(path) {
        Ok(guarded) => Ok(guarded),
        Err(original_error) => {
            let Some(editable_context) =
                internal_context.and_then(|context| context.editable.as_ref())
            else {
                return Err(original_error);
            };
            match check_editable_internal_path_with_context(
                &path_to_permission_text(path),
                editable_context,
            ) {
                InternalPathPermission::Allow { .. } => {
                    PathGuard::new([exact_root_for_path(path)])?.guard_resolve_for_write(path)
                }
                InternalPathPermission::Passthrough => Err(original_error),
            }
        }
    }
}

fn guard_exact_path(path: &Path) -> Result<GuardedPath, PermissionError> {
    PathGuard::new([exact_root_for_path(path)])?.guard_resolve(path)
}

fn exact_root_for_path(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.to_path_buf())
}

fn path_to_permission_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}
