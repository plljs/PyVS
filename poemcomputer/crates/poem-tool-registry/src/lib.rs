//! PoemAI 工具注册表。
//!
//! 本 crate 提供工具注册表功能，包含：
//! - 工具注册与版本管理
//! - 基于 semver 的依赖解析
//! - 工具发现与搜索
//! - 权限管理

pub mod error;
pub mod primitives;
pub mod registry;
pub mod resolver;

pub use error::{RegistryError, RegistryResult};
pub use primitives::{ToolDef, ToolDependency, ToolId, ToolInstance, ToolQuery};
pub use registry::{RegistryStats, ToolRegistry};
pub use resolver::{DependencyCheck, DependencyResolver, ResolutionResult};
