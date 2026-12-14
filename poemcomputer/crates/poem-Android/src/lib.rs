//! PoemAI 原生 Happy 客户端协议（手机中继）。
//!
//! 本 crate 目前只含**不依赖网络**的纯逻辑层，可脱离服务器单测：
//! - [`crypto`]：AES-256-GCM / NaCl box / Ed25519，对照 Happy `encryption.ts`
//! - [`envelope`]：会话协议事件（9 种，协议已冻结，不新增）
//! - [`frames`]：Engine.IO v4 + Socket.IO v5 文本帧编解码
//! - [`cursor`]：接收游标（只因收到的消息推进）
//! - [`mapper`]：`QueryEvent` → 会话事件的状态机
//! - [`permission`]：`agentState` 的 requests / completedRequests 维护
//!
//! 传输层（HTTP、WebSocket、重连、RPC）见 `plans/happy-native-integration.md` 的 P1/P2。
pub mod attachments;
pub mod cli_args;
pub mod credentials;
pub mod crypto;
pub mod cursor;
pub mod envelope;
pub mod error;
pub mod frames;
pub mod http;
pub mod key_rule;
pub mod login;
pub mod mapper;
pub mod model_sync;
pub mod permission;
pub mod relay_queue;
pub mod session;

pub use key_rule::is_valid_api_key;

pub use error::HappyError;
