//! PoemAI 远程 bridge。
//!
//! 本 crate 实现 bridge、transport（WebSocket + SSE）、remote session 管理、
//! 消息路由、权限桥接和断线重连。

pub mod bridge;
pub mod bridge_api;
pub mod cache;
pub mod code_session_api;
pub mod config;
pub mod cross_session;
pub mod error;
pub mod memos_sqlite_api;
pub mod message_adapter;
pub mod message_routing;
pub mod network_guard;
pub mod permission;
pub mod permission_bridge;
pub mod platform;
pub mod preconditions;
pub mod session_manager;
pub mod session_runtime;
pub mod teleport;
pub mod transport;
pub mod work_secret;

pub use bridge::{BridgeMessage, BridgeState, RemoteBridge};
pub use bridge_api::{
    BridgeApiClient, BridgeApiConfig, BridgeEnvironmentConfig, DeliveryAckRecord, DeliveryStatus,
    WorkResponse,
};
pub use cache::{RemoteCache, RemoteCacheEntry};
pub use code_session_api::{CodeSessionApiClient, RemoteCredentials};
pub use config::{RemoteConfig, RemoteRuntime};
pub use cross_session::{
    BridgeCrossSessionTransport, CrossSessionSendRequest, CrossSessionSendStatus,
    UdsCrossSessionTransport,
};
pub use error::RemoteError;
pub use memos_sqlite_api::{MemOSSqliteApi, MemosSqliteApi, MemosSqliteMemoryApi};
pub use message_adapter::{
    ConvertedMessage, MessageAdapter, SDKControlRequest, SDKControlRequestSubtype,
    SDKControlResponse, SDKMessage, SDKMessageType,
};
pub use message_routing::{
    BoundedUUIDSet, IngressRouter, IngressRouterConfig, RoutingAction, RoutingResult,
};
pub use permission::{RemotePermission, RemotePermissionMode};
pub use permission_bridge::{
    PermissionBehavior, PermissionRequestDetail, RemotePermissionBridge, RemoteToolDescriptor,
    SyntheticAssistantMessage, ToolStub,
};
pub use platform::{RemotePlatform, normalize_remote_target};
pub use preconditions::{
    RemoteManagedSettings, RemoteManagedSettingsAudit, RemotePreconditionReport,
    RemotePreconditions, RemoteSessionProgress, audit_managed_settings, check_remote_preconditions,
    session_progress,
};
pub use session_manager::{RemoteSessionConfig, RemoteSessionManager, SessionEvent, SessionState};
pub use session_runtime::{
    RemoteCancellationToken, RemoteSessionRuntime, RemoteSessionRuntimeRunConfig,
    RemoteSessionRuntimeRunResult, RemoteSessionRuntimeStep, RemoteSessionRuntimeStopReason,
    build_session_sse_stream_url,
};
pub use teleport::{
    TeleportHandoffAudit, TeleportHandoffSnapshot, TeleportSession, TeleportSnapshot,
    audit_teleport_handoff,
};
pub use transport::{
    ReconnectConfig, ReconnectState, SSEHttpTransportAdapter, SSETransport, TransportFrame,
    TransportKind, TransportState, WebSocketLikeTransport, redacted_text,
};
pub use work_secret::{build_ccr_v2_sdk_url, build_sdk_url, same_session_id};
