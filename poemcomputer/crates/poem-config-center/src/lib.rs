//! PoemAI配置中心模块。
//!
//! 提供配置管理系统，支持：
//! - 分层配置存储
//! - 多配置源（文件、环境变量、CLI参数）
//! - 热重载支持
//! - Schema验证
//! - 变更通知
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

pub mod error;
pub mod primitives;
pub mod store;
pub mod watcher;

pub use error::{ConfigError, ConfigResult};
pub use primitives::{
    ConfigChangeEvent, ConfigKey, ConfigSchema, ConfigSource, ConfigType, ConfigValidationError,
    ConfigValue,
};
pub use store::ConfigStore;
pub use watcher::ConfigWatcher;
