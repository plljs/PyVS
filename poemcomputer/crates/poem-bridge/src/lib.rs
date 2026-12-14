//! PoemAI Bridge系统模块。
//!
//! 实现远程控制和桌面应用通信的桥接层。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6
//!
//! ## 核心组件
//!
//! - **API客户端**: 带OAuth认证的HTTP客户端
//! - **消息传递**: WebSocket消息解析、路由和去重
//! - **会话运行器**: 子进程生命周期管理
//! - **传输层**: SSE、WebSocket和混合传输
//!
//! ## 使用示例
//!
//! ```rust,ignore
//! use poem_bridge::{BridgeApiClient, BridgeConfig};
//!
//! let client = BridgeApiClient::new(config);
//! let session = client.create_bridge_session().await?;
//! ```

pub mod api;
pub mod config;
pub mod error;
pub mod messaging;
pub mod session_runner;
pub mod transport;
pub mod types;

pub use api::{BridgeApiClient, BridgeApiDeps};
pub use config::{BridgeConfig, BridgeMode, SpawnMode};
pub use error::{BridgeError, BridgeFatalError, BridgeResult};
pub use messaging::{
    BoundedUuidSet, ControlApplyResult, ControlRequestHandler, extract_title_text,
    handle_ingress_message, handle_server_control_request, is_el_bridge_message, is_sdk_message,
};
pub use session_runner::{
    SessionHandle, SessionSpawner, SpawnOptions, create_session_spawner, extract_activity,
};
pub use transport::{
    BridgeTransport, HybridTransport, SseTransport, SseTransportConfig, TransportEvent,
    TransportType, WebSocketTransport, WebSocketTransportConfig,
};
pub use types::{
    BridgeSession, ControlRequest, ControlResponse, PermissionPolicy, RemoteCredentials,
    SdkMessage, SessionActivity, SessionDoneStatus, WorkData, WorkResponse, WorkSecret, tool_verb,
};
