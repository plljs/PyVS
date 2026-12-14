//! PoemAI 工具库。
//!
//! 本模块对齐 TS `utils/` 目录，提供所有工具函数。

pub mod array;
pub mod auth;
pub mod config;
pub mod deprecation;
pub mod file;
pub mod git;
pub mod messages;
pub mod model;
pub mod model_registry;
pub mod path;
pub mod permissions;
pub mod settings;
pub mod shell;
pub mod string;

// 导出 deprecation 模块的公共 API
pub use deprecation::{
    DEPRECATION_REGISTRY, DeprecationInfo, DeprecationLevel, check_deprecation,
    get_deprecation_warning, get_replacement, needs_migration,
};
