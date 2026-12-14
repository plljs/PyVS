//! PoemAI 钩子系统。
//!
//! 本模块对齐 TS `utils/hooks/`，提供完整的钩子功能。
//!
//! # 事件发射状态
//!
//! 下表记录每个 [`types::HookEventType`] 在代码中是否真的有发射点（已通过 `rg` 核对）。
//! 声明了但没有发射点的事件，用户配置的钩子永远不会执行。
//!
//! | 事件 | 状态 | 发射位置 |
//! |------|------|----------|
//! | `UserPromptSubmit` | 已发射 | `poem-core/src/real_loop.rs` `run_query_lifecycle_hooks` |
//! | `PreToolUse` | 已发射 | `poem-core/src/real_loop.rs` `run_pre_tool_use_hook_integration` |
//! | `PostToolUse` | 已发射 | `poem-core/src/real_loop.rs` `apply_post_tool_use_hook_integration` |
//! | `PostToolUseFailure` | 已发射 | `poem-core/src/real_loop.rs` `run_post_tool_use_failure_hook_integration` |
//! | `Stop` | 已发射 | `poem-core/src/real_loop.rs` 查询循环 `EndTurn` 分支 |
//! | `StopFailure` | 已发射（观察性） | `poem-core/src/real_loop.rs` `run_query_loop_observing_failure` |
//! | `PreCompact` | 已发射（观察性） | `poem-core/src/real_loop.rs` 自动压缩分支，压缩开始前 |
//! | `PostCompact` | 已发射（观察性） | `poem-core/src/real_loop.rs` 自动压缩分支，仅在消息确实变化时 |
//! | `SessionStart` / `Setup` | 仅插件过滤，未发射 | `poem-cli/src/runtime.rs` 只过滤插件声明，无发射点 |
//! | `SubagentStop` | 仅匹配，未发射 | `poem-cli/src/model_hook_runtime.rs` 只把它当作 Stop 类；无 `subagent_stop_event` 调用 |
//! | `SubagentStart` | 未发射 | 子代理启动路径无钩子集成（`poem-cli/src/agent_runtime.rs`） |
//! | `SessionEnd` | 未发射 | 待接入 `poem-cli/src/runtime.rs`（会话收尾处） |
//! | `PermissionRequest` | 未发射 | 待接入 `poem-core/src/permission_gate.rs`（权限请求入口） |
//! | `PermissionDenied` | 未发射 | 待接入 `poem-core/src/permission_gate.rs`（拒绝分支） |
//! | `Notification` | 未发射 | 无通知发送点 |
//! | `PreSession` / `PostSession` / `PreMessage` / `PostMessage` | 未发射（旧版） | 无发射点，仅保留兼容 |
//! | `Custom(..)` | 按名称发射 | 由调用方决定 |
//!
//! 观察性事件（PreCompact/PostCompact/StopFailure）只记录结果，钩子的阻止、超时或失败
//! 都被忽略，不会影响查询。
//!
//! 支持 PreToolUse、PostToolUse、Stop、SubagentStop、Notification 等事件类型。

pub mod aggregation;
pub mod config;
pub mod events;
pub mod executor;
pub mod hook_events;
pub mod matcher;
pub mod permission_bridge;
pub mod registry;
pub mod session;
pub mod ssrf_guard;
pub mod types;
