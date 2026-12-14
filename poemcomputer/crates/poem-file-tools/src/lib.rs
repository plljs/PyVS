//! PoemAI 文件工具模块。
//!
//! 本 crate 重建 FileRead、FileWrite、FileEdit 的真实文件系统边界。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

pub mod edit;
pub mod error;
mod internal_permission;
pub mod read;
mod secret_guard;
pub mod write;

pub use edit::{
    AppliedPatchDelta, DeltaSummary, FileChange, FileEditRequest, FileEditResult, FileEditTool,
    FileMultiEditApplied, FileMultiEditItem, FileMultiEditRequest, FileMultiEditResult,
};
pub use error::FileToolError;
pub use internal_permission::FileToolInternalPathContext;
pub use read::{FileReadRequest, FileReadResult, FileReadTool};
pub use write::{FileWriteRequest, FileWriteTool, WriteMode, WriteResult};
