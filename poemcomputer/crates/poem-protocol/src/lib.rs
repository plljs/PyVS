//! PoemAI 跨进程协议类型模块。
//!
//! 本 crate 保存可以被旧实现、Rust core 和测试 fixture 共享的稳定数据形状。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

pub mod audit;
pub mod capability;
pub mod envelope;
pub mod ids;
pub mod ipc;
pub mod message;
pub mod permission;
pub mod schema;
pub mod tool;

pub use audit::{
    OutboundAuditChannel, OutboundAuditEvent, clear_outbound_audit, configure_outbound_audit_log,
    outbound_audit_snapshot, record_outbound_audit,
};
pub use capability::{
    CAPABILITY_MANIFEST_SCHEMA_VERSION, CapabilityManifest, McpServerCapabilityDiagnostic,
    SandboxBackendCapability,
};
pub use envelope::{
    EnvelopeKind, ProtocolEnvelope, ProtocolErrorPayload, TranscriptSummary, summarize_transcript,
};
pub use ids::{ProtocolError, ProtocolVersion, SessionId, ToolUseId};
pub use ipc::{BackendKind, CoreHelloRequest, CoreHelloResponse};
pub use message::{
    ContentBlock, ImageDetail, LegacyAttachment, Message, MessageCacheControl, MessageRole,
    QueryEvent, SkillContextBinding, ToolResultContentBlock, legacy_attachment_events_from_ts_json,
    validate_tool_pairing,
};
pub use permission::{
    PermissionBehavior, PermissionMode, PermissionRequest, PermissionResponse, RuleSource,
    SandboxPermissionRequest, SandboxPermissionResponse, ToolPermissionRule,
    ToolPermissionRulesBySource, canonical_permission_mode, permission_behavior_for_mode,
};
pub use schema::{SchemaViolation, validate_json_schema};
pub use tool::{ToolResult, ToolUse};

pub use message::ProviderReasoningState;
