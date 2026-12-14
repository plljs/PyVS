//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

//! PoemAI 搜索工具。
//!
//! 本 crate 启动 GlobTool 和 GrepTool 的 Rust 重建，提供路径守卫、排序和基础 ignore。

pub mod error;
pub mod glob;
pub mod grep;
pub mod ignore;
pub mod pattern;

pub use error::SearchError;
pub use glob::{GlobConfig, GlobRequest, GlobResult, GlobTool, glob_matches};
pub use grep::{GrepCountResult, GrepMatch, GrepOutputMode, GrepRequest, GrepTool};
pub use ignore::IgnoreRules;
pub use pattern::{SearchPattern, SearchPatternKind};
