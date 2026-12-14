//! PoemAI GUI Core - 共享核心逻辑

pub mod api;
pub mod cron;
pub mod events;
pub mod mcp;
pub mod model_context;
pub mod permission;
pub mod query;
pub mod runtime;
pub mod session;

pub use api::*;
pub use events::*;
pub use mcp::*;
pub use permission::*;
pub use query::*;
pub use runtime::*;
pub use session::*;

// 添加必要的依赖
pub use poem_api;
pub use poem_protocol;
pub use poem_tools;

/// 切换模型后的生效上限（CLI 与 GUI 共用的规则，实现在 poem-core 能力表）。
pub fn resolve_switched_model_limits(
    model: &str,
    per_model_context_window: Option<usize>,
    per_model_max_tokens: Option<u32>,
) -> poem_core::model_capabilities::EffectiveModelLimits {
    poem_core::model_capabilities::resolve_switched_model_limits(
        model,
        per_model_context_window,
        per_model_max_tokens,
    )
}
