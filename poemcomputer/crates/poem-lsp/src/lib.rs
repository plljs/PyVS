//! PoemAI LSP 能力库。
//!
//! 本 crate 重建 jsonrpc、lsp-types、diagnostics 和 symbols 的可测试核心边界。
//!
//! ## 模块概述
//!
//! - [`jsonrpc`] - JSON-RPC 协议层
//! - [`transport`] - 进程通信传输层（spawn LSP 服务器）
//! - [`types`] - LSP 类型定义（Position, Range, TextDocument）
//! - [`lifecycle`] - LSP 生命周期状态机
//! - [`completion`] - 代码补全
//! - [`hover`] - 悬停信息
//! - [`diagnostics`] - 诊断信息

pub mod code_actions;
pub mod completion;
pub mod diagnostic_registry;
pub mod diagnostics;
pub mod error;
pub mod formatting;
pub mod hover;
mod incoming_diagnostics;
pub mod jsonrpc;
pub mod lifecycle;
pub mod lsp_tool;
pub mod lsp_types;
pub mod manager_state;
pub mod references;
pub mod server_manager;
pub mod symbols;
pub mod transport;
pub mod types;

pub use code_actions::{CodeAction, CodeActionKind, CodeActionProvider};
pub use completion::CompletionProvider;
pub use diagnostics::{Diagnostic, DiagnosticSeverity, DiagnosticStore};
pub use error::LspError;
pub use formatting::{FormattingOptions, FormattingProvider, TextEdit};
pub use hover::{HoverProvider, SymbolInfo};
pub use jsonrpc::{JsonRpcId, JsonRpcMessage, JsonRpcRouter};
pub use lifecycle::LspLifecycle;
pub use lsp_tool::{LspOperation, LspToolIntegrator, LspToolRequest, LspToolResponse};
pub use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, CompletionItem,
    CompletionItemKind, CompletionList, Definition, DocumentSymbol, Hover, HoverContents,
    InitializeResult, Location, MarkupContent, MarkupKind, Position, Range, ServerCapabilities,
    SymbolInformation, SymbolKind, parse_completion_response, parse_definition_response,
    parse_document_symbol_response, parse_hover_response, parse_references_response,
};
pub use manager_state::{InitializationState, LspManagerState};
pub use references::{Reference, ReferenceKind, ReferenceProvider};
pub use server_manager::{LspServerConfig, LspServerManager, RunningServer};
pub use symbols::SymbolIndex;
pub use transport::{LspClient, LspMessageReader, LspTransport};
pub use types::TextDocument;

pub use diagnostic_registry::{
    DiagnosticFile, LspDiagnosticDelivery, LspDiagnosticRegistry, PendingLspDiagnostic,
};
