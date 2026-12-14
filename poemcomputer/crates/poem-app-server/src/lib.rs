//! PoemAI app-server 模式。
//!
//! 提供一个 newline-delimited JSON-RPC 2.0 服务，通过 stdio 暴露与 GUI
//! 等价的查询能力（`initialize`/`newSession`/`query`/`cancel`/`shutdown`），
//! 并以 `session/event` 通知流式回传 `QueryEvent`。
//!
//! 查询执行完全复用 `poem_gui_core::QueryProcessor`，即 GUI/TUI 共享的
//! 同一核心运行时（`poem-cli::runtime`），因此 app-server 不引入独立的模型
//! 循环、工具注册表或权限逻辑——它只是一个协议适配层。
//!
//! ## 使用
//!
//! ```no_run
//! # async fn run() -> Result<(), poem_app_server::AppServerError> {
//! let server = poem_app_server::AppServer::new(None);
//! let stdin = tokio::io::stdin();
//! let stdout = tokio::io::stdout();
//! server.run(stdin, stdout).await?;
//! # Ok(())
//! # }
//! ```

pub mod cube_registration;
pub mod error;
pub mod event_map;
pub mod http_memory_api;
pub mod http_server;
pub mod memory_agent_api;
pub mod memory_api;
pub mod memos_admin_api;
pub mod memos_generation;
pub mod memos_retrieval;
pub mod protocol;
pub mod server;
pub mod transport;

pub use error::AppServerError;
pub use event_map::query_event_to_payload;
pub use http_memory_api::{
    AUTH_SUPPORTED, HttpMethod, HttpRequest, HttpResponse, HttpRoute, MemOsHttpAdapter,
    RATE_LIMIT_SUPPORTED,
};
pub use http_server::{HttpPrincipal, HttpServerConfig, MemOsHttpServer};
pub use memory_agent_api::{
    AgentConfigRequest, AgentRequest, AgentResponse, AgentStepResponse, ChatRequest, ChatResponse,
    MemOsAgentAdapter, MemoryAgentApiError, MemoryResponse as AgentMemoryResponse,
};
pub use memory_api::{
    AddMemoryRequest, CreateCubeRequest, CreateCubeResponse, DeleteMemoryRequest,
    ExportMemoryRequest, FeedbackRequest, ImportMemoryRequest, MemoryApi, MemoryApiError,
    MemoryIdentity, MemoryResponse, SearchMemoryRequest, SearchMemoryResponse, UpdateMemoryRequest,
};
pub use memos_admin_api::{
    CreatedMemOsApiKey, MemOsAdmin, MemOsAdminApi, MemOsAdminBootstrap, MemOsAdminError,
    MemOsApiKey, MemosAdminApi,
};
pub use server::{AppServer, SERVER_NAME, SERVER_VERSION, SUPPORTED_METHODS};

mod http_cube_runtime;
mod http_dream;
mod http_dream_hooks;
mod http_dream_search;
mod http_scheduler;
mod http_skill_download;
mod memos_dream_graph_runtime;
pub use http_dream_hooks::{DREAM_AFTER_PERSIST, DREAM_BEFORE_PERSIST, DreamPersistenceHook};

pub mod entrypoints;
