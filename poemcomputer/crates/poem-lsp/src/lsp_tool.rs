//! LSP Tool 集成模块。
//!
//! 将真实的 LSP transport 与 typed response 解析连接。
//! 对齐 TS `src/tools/LSPTool/` 的 9 个操作：
//! goToDefinition, findReferences, hover, documentSymbol,
//! workspaceSymbol, goToImplementation, prepareCallHierarchy,
//! incomingCalls, outgoingCalls。
//!
//! 该模块是 Provider 和 Transport 之间的桥梁。

use crate::LspError;
use crate::lsp_types::*;
use crate::server_manager::LspServerConfig;
use crate::transport::LspClient;
use poem_i18n::{t, t_with_params};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tokio::time::timeout;

/// LSP 工具操作类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspOperation {
    /// 跳转到定义。
    GoToDefinition,
    /// 查找引用。
    FindReferences,
    /// 悬停信息。
    Hover,
    /// 文档符号。
    DocumentSymbol,
    /// 工作区符号。
    WorkspaceSymbol,
    /// 跳转到实现。
    GoToImplementation,
    /// 准备调用层次。
    PrepareCallHierarchy,
    /// 传入调用。
    IncomingCalls,
    /// 传出调用。
    OutgoingCalls,
}

impl LspOperation {
    /// 从字符串解析操作类型。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "goToDefinition" | "definition" => Some(Self::GoToDefinition),
            "findReferences" | "references" => Some(Self::FindReferences),
            "hover" => Some(Self::Hover),
            "documentSymbol" | "document_symbol" => Some(Self::DocumentSymbol),
            "workspaceSymbol" | "workspace_symbol" => Some(Self::WorkspaceSymbol),
            "goToImplementation" | "implementation" => Some(Self::GoToImplementation),
            "prepareCallHierarchy" | "prepare_call_hierarchy" => Some(Self::PrepareCallHierarchy),
            "incomingCalls" | "incoming_calls" => Some(Self::IncomingCalls),
            "outgoingCalls" | "outgoing_calls" => Some(Self::OutgoingCalls),
            _ => None,
        }
    }

    /// 所有操作列表。
    pub fn all_operations() -> Vec<Self> {
        vec![
            Self::GoToDefinition,
            Self::FindReferences,
            Self::Hover,
            Self::DocumentSymbol,
            Self::WorkspaceSymbol,
            Self::GoToImplementation,
            Self::PrepareCallHierarchy,
            Self::IncomingCalls,
            Self::OutgoingCalls,
        ]
    }
}

/// LSP Tool 请求参数。
#[derive(Debug, Clone)]
pub struct LspToolRequest {
    /// 操作类型。
    pub operation: LspOperation,
    /// 文件路径。
    pub file_path: String,
    /// 行号（1-based，对齐 TS）。
    pub line: u32,
    /// 列号（1-based，对齐 TS）。
    pub character: u32,
    /// 查询文本（仅用于 workspaceSymbol）。
    pub query: Option<String>,
}

/// LSP Tool 响应。
#[derive(Debug, Clone)]
pub struct LspToolResponse {
    /// 操作类型。
    pub operation: LspOperation,
    /// 结果文本。
    pub result_text: String,
    /// 是否成功。
    pub success: bool,
    /// 错误消息（如果有）。
    pub error_message: Option<String>,
}

/// LSP Tool 集成器。
///
/// 将 LSP 操作请求路由到正确的 LSP 服务器，
/// 执行 JSON-RPC 请求，并将原始响应解析为类型化结果。
pub struct LspToolIntegrator {
    /// 已启动的 LSP 客户端映射（按语言 ID）。
    clients: HashMap<String, LspClient>,
    /// LSP 服务器配置映射（按语言 ID）。
    server_configs: HashMap<String, LspServerConfig>,
    /// 请求超时时间。
    timeout: Duration,
    /// 重试次数。
    max_retries: usize,
}

impl LspToolIntegrator {
    /// 创建 LSP Tool 集成器。
    pub fn new(timeout: Duration) -> Self {
        Self {
            clients: HashMap::new(),
            server_configs: HashMap::new(),
            timeout,
            max_retries: 3,
        }
    }

    /// 注册 LSP 服务器配置。
    pub fn register_server(&mut self, config: LspServerConfig) {
        self.server_configs
            .insert(config.language_id.clone(), config);
    }

    /// 注册默认 LSP 服务器配置。
    pub fn register_default_servers(&mut self) {
        // Rust
        self.register_server(LspServerConfig {
            language_id: "rust".to_string(),
            command: "rust-analyzer".to_string(),
            args: vec![],
            extensions: vec!["rs".to_string()],
            root_uri: None,
        });

        // TypeScript/JavaScript
        self.register_server(LspServerConfig {
            language_id: "typescript".to_string(),
            command: "typescript-language-server".to_string(),
            args: vec!["--stdio".to_string()],
            extensions: vec![
                "ts".to_string(),
                "tsx".to_string(),
                "js".to_string(),
                "jsx".to_string(),
            ],
            root_uri: None,
        });

        // Python
        self.register_server(LspServerConfig {
            language_id: "python".to_string(),
            command: "pylsp".to_string(),
            args: vec![],
            extensions: vec!["py".to_string()],
            root_uri: None,
        });

        // Go
        self.register_server(LspServerConfig {
            language_id: "go".to_string(),
            command: "gopls".to_string(),
            args: vec![],
            extensions: vec!["go".to_string()],
            root_uri: None,
        });

        // C/C++
        self.register_server(LspServerConfig {
            language_id: "c".to_string(),
            command: "clangd".to_string(),
            args: vec![],
            extensions: vec![
                "c".to_string(),
                "cpp".to_string(),
                "h".to_string(),
                "hpp".to_string(),
            ],
            root_uri: None,
        });
    }

    /// 根据文件路径确定语言 ID。
    pub fn language_id_for_file(&self, file_path: &str) -> Option<String> {
        let extension = Path::new(file_path)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");

        for config in self.server_configs.values() {
            if config.extensions.iter().any(|ext| ext == extension) {
                return Some(config.language_id.clone());
            }
        }
        None
    }

    /// 确保指定语言的 LSP 服务器已启动。
    async fn ensure_client(&mut self, language_id: &str, root_uri: &str) -> Result<(), LspError> {
        if self.clients.contains_key(language_id) {
            return Ok(());
        }

        let config =
            self.server_configs
                .get(language_id)
                .ok_or_else(|| LspError::InvalidInput {
                    reason: t_with_params(
                        "lsp.error.serverNotRegistered",
                        &[("language", language_id)],
                    ),
                })?;

        let mut client = LspClient::start_with_root_uri(
            &config.command,
            &config.args.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            Some(root_uri),
        )
        .await?;

        // 初始化
        let _init_result = client.initialize(root_uri, "PoemAI", "1.0").await?;
        client.initialized().await?;

        self.clients.insert(language_id.to_string(), client);
        Ok(())
    }

    /// 执行 LSP Tool 请求。
    ///
    /// 这是核心方法：路由请求到正确的 LSP 服务器，
    /// 发送 JSON-RPC 请求，解析响应并格式化结果。
    pub async fn execute(&mut self, request: LspToolRequest) -> Result<LspToolResponse, LspError> {
        // 确定语言
        let language_id = self.language_id_for_file(&request.file_path).or_else(|| {
            // 尝试从文件内容推断（简化：只从路径推断）
            None
        });

        let language_id = match language_id {
            Some(id) => id,
            None => {
                return Ok(LspToolResponse {
                    operation: request.operation,
                    result_text: String::new(),
                    success: false,
                    error_message: Some(t_with_params(
                        "lsp.error.cannotDetermineLanguage",
                        &[("path", &request.file_path)],
                    )),
                });
            }
        };

        // 确保 LSP 服务器已启动
        let workspace = std::env::current_dir().map_err(|error| LspError::InvalidInput {
            reason: error.to_string(),
        })?;
        let root_uri = path_to_file_uri(&workspace)?;
        self.ensure_client(&language_id, &root_uri).await?;

        let client = self
            .clients
            .get_mut(&language_id)
            .ok_or_else(|| LspError::InvalidInput {
                reason: t_with_params("lsp.error.clientUnavailable", &[("language", &language_id)]),
            })?;

        // 将文件路径转换为 URI
        let file_path = std::path::Path::new(&request.file_path);
        let absolute_path = if file_path.is_absolute() {
            file_path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|error| LspError::InvalidInput {
                    reason: error.to_string(),
                })?
                .join(file_path)
        };
        let uri = path_to_file_uri(&absolute_path)?;

        // 将 1-based 行号转换为 0-based（LSP 协议使用 0-based）
        let line_0 = request.line.saturating_sub(1);
        let character_0 = request.character.saturating_sub(1);

        // 构建请求参数
        let params = match request.operation {
            LspOperation::GoToDefinition
            | LspOperation::GoToImplementation
            | LspOperation::FindReferences => {
                serde_json::json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                })
            }
            LspOperation::Hover => {
                serde_json::json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                })
            }
            LspOperation::DocumentSymbol => {
                serde_json::json!({
                    "textDocument": { "uri": uri }
                })
            }
            LspOperation::WorkspaceSymbol => {
                serde_json::json!({
                    "query": request.query.unwrap_or_default()
                })
            }
            LspOperation::PrepareCallHierarchy => {
                serde_json::json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                })
            }
            LspOperation::IncomingCalls | LspOperation::OutgoingCalls => {
                serde_json::json!({
                    "item": {
                        "uri": uri,
                        "range": {
                            "start": { "line": line_0, "character": character_0 },
                            "end": { "line": line_0, "character": character_0 + 1 }
                        }
                    }
                })
            }
        };

        // 确定 JSON-RPC 方法名
        let method = match request.operation {
            LspOperation::GoToDefinition => "textDocument/definition",
            LspOperation::GoToImplementation => "textDocument/implementation",
            LspOperation::FindReferences => "textDocument/references",
            LspOperation::Hover => "textDocument/hover",
            LspOperation::DocumentSymbol => "textDocument/documentSymbol",
            LspOperation::WorkspaceSymbol => "workspace/symbol",
            LspOperation::PrepareCallHierarchy => "textDocument/prepareCallHierarchy",
            LspOperation::IncomingCalls => "callHierarchy/incomingCalls",
            LspOperation::OutgoingCalls => "callHierarchy/outgoingCalls",
        };

        // 发送请求并读取响应（带重试）
        let mut last_error = None;
        for attempt in 0..self.max_retries {
            match timeout(self.timeout, client.request(method, params.clone())).await {
                Err(_) => {
                    return Ok(LspToolResponse {
                        operation: request.operation,
                        result_text: String::new(),
                        success: false,
                        error_message: Some(t_with_params(
                            "lsp.error.requestTimeout",
                            &[("ms", &self.timeout.as_millis().to_string())],
                        )),
                    });
                }
                Ok(Ok(response)) => {
                    // 解析响应
                    let result_text = self.format_response(&request.operation, &response);
                    return Ok(LspToolResponse {
                        operation: request.operation,
                        result_text,
                        success: true,
                        error_message: None,
                    });
                }
                Ok(Err(LspError::InvalidInput { reason }))
                    if reason.contains("ContentModified") && attempt < self.max_retries - 1 =>
                {
                    // ContentModified 错误，重试
                    last_error = Some(reason);
                    continue;
                }
                Ok(Err(e)) => {
                    return Ok(LspToolResponse {
                        operation: request.operation,
                        result_text: String::new(),
                        success: false,
                        error_message: Some(e.to_string()),
                    });
                }
            }
        }

        Ok(LspToolResponse {
            operation: request.operation,
            result_text: String::new(),
            success: false,
            error_message: last_error,
        })
    }

    /// 格式化 LSP 响应为人类可读文本。
    fn format_response(&self, operation: &LspOperation, response: &serde_json::Value) -> String {
        // 检查是否有 result 字段
        let result = response.get("result").cloned().unwrap_or(response.clone());

        // null 结果
        if result.is_null() {
            return t_with_params(
                "lsp.format.noResult",
                &[("operation", &operation_name(operation))],
            );
        }

        match operation {
            LspOperation::GoToDefinition | LspOperation::GoToImplementation => {
                match parse_definition_response(&result) {
                    Some(Definition::Single(loc)) => t_with_params(
                        "lsp.format.definitionSingle",
                        &[
                            ("operation", &operation_name(operation)),
                            ("uri", &loc.uri),
                            ("path", &file_path_from_uri(&loc.uri)),
                            ("line", &(loc.range.start.line + 1).to_string()),
                            ("startCol", &(loc.range.start.character + 1).to_string()),
                            ("endCol", &(loc.range.end.character + 1).to_string()),
                        ],
                    ),
                    Some(Definition::Multiple(locs)) => {
                        let entries = locs
                            .iter()
                            .map(|loc| {
                                t_with_params(
                                    "lsp.format.locationEntry",
                                    &[
                                        ("path", &file_path_from_uri(&loc.uri)),
                                        ("line", &(loc.range.start.line + 1).to_string()),
                                        ("startCol", &(loc.range.start.character + 1).to_string()),
                                        ("endCol", &(loc.range.end.character + 1).to_string()),
                                    ],
                                )
                            })
                            .collect::<Vec<_>>();
                        t_with_params(
                            "lsp.format.definitionMultiple",
                            &[
                                ("operation", &operation_name(operation)),
                                ("count", &locs.len().to_string()),
                                ("entries", &entries.join("\n")),
                            ],
                        )
                    }
                    None => format_definition_raw(&result),
                }
            }
            LspOperation::FindReferences => match parse_references_response(&result) {
                Some(locations) => {
                    let entries = locations
                        .iter()
                        .map(|loc| {
                            t_with_params(
                                "lsp.format.locationEntrySimple",
                                &[
                                    ("path", &file_path_from_uri(&loc.uri)),
                                    ("line", &(loc.range.start.line + 1).to_string()),
                                    ("startCol", &(loc.range.start.character + 1).to_string()),
                                    ("endCol", &(loc.range.end.character + 1).to_string()),
                                ],
                            )
                        })
                        .collect::<Vec<_>>();
                    t_with_params(
                        "lsp.format.referencesFound",
                        &[
                            ("count", &locations.len().to_string()),
                            ("entries", &entries.join("\n")),
                        ],
                    )
                }
                None => format_references_raw(&result),
            },
            LspOperation::Hover => match parse_hover_response(&result) {
                Some(hover) => format_hover(&hover),
                None => format_hover_raw(&result),
            },
            LspOperation::DocumentSymbol => match parse_document_symbol_response(&result) {
                Some(symbols) => format_symbols(&symbols),
                None => format_symbols_raw(&result),
            },
            LspOperation::WorkspaceSymbol => format_symbols_raw(&result),
            LspOperation::PrepareCallHierarchy => format_call_hierarchy_items_raw(&result),
            LspOperation::IncomingCalls => format_call_hierarchy_incoming_raw(&result),
            LspOperation::OutgoingCalls => format_call_hierarchy_outgoing_raw(&result),
        }
    }

    /// 关闭所有 LSP 客户端。
    pub async fn shutdown_all(&mut self) -> Result<(), LspError> {
        for (language_id, client) in self.clients.iter_mut() {
            if let Err(e) = client.shutdown().await {
                tracing::warn!(
                    "{}",
                    t_with_params(
                        "lsp.error.shutdownFailed",
                        &[("language", language_id), ("error", &e.to_string())]
                    )
                );
            }
        }
        self.clients.clear();
        Ok(())
    }
}

// ============================================================================
// 格式化辅助函数
// ============================================================================

fn operation_name(op: &LspOperation) -> String {
    match op {
        LspOperation::GoToDefinition => t("lsp.op.definition"),
        LspOperation::GoToImplementation => t("lsp.op.implementation"),
        LspOperation::FindReferences => t("lsp.op.references"),
        LspOperation::Hover => t("lsp.op.hover"),
        LspOperation::DocumentSymbol => t("lsp.op.documentSymbol"),
        LspOperation::WorkspaceSymbol => t("lsp.op.workspaceSymbol"),
        LspOperation::PrepareCallHierarchy => t("lsp.op.callHierarchy"),
        LspOperation::IncomingCalls => t("lsp.op.incomingCalls"),
        LspOperation::OutgoingCalls => t("lsp.op.outgoingCalls"),
    }
}

fn file_path_from_uri(uri: &str) -> String {
    uri.strip_prefix("file:///").unwrap_or(uri).to_string()
}

/// 将本地绝对路径转换为 `file://` URI（由 `url` crate 负责百分号编码与平台分隔符处理）。
fn path_to_file_uri(path: &std::path::Path) -> Result<String, LspError> {
    url::Url::from_file_path(path)
        .map(|url| url.to_string())
        .map_err(|()| LspError::InvalidInput {
            reason: format!("cannot convert path to file URI: {}", path.display()),
        })
}

fn format_hover(hover: &Hover) -> String {
    match &hover.contents {
        HoverContents::Plain(text) => text.clone(),
        HoverContents::Markup(markup) => markup.value.clone(),
        HoverContents::Multiple(items) => items
            .iter()
            .map(|item| match item {
                MarkedString::String(s) => s.clone(),
                MarkedString::CodeBlock { language, value } => {
                    format!("```{}\n{}\n```", language, value)
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

fn format_symbols(symbols: &[DocumentSymbol]) -> String {
    let mut lines = Vec::new();
    format_symbols_recursive(symbols, 0, &mut lines);
    lines.join("\n")
}

fn format_symbols_recursive(symbols: &[DocumentSymbol], depth: usize, lines: &mut Vec<String>) {
    for symbol in symbols {
        let indent = "  ".repeat(depth);
        let kind_name = symbol_kind_name(symbol.kind);
        lines.push(t_with_params(
            "lsp.format.symbolEntry",
            &[
                ("indent", &indent),
                ("kind", &kind_name),
                ("name", &symbol.name),
                ("startLine", &(symbol.range.start.line + 1).to_string()),
                ("endLine", &(symbol.range.end.line + 1).to_string()),
            ],
        ));
        if let Some(children) = &symbol.children {
            format_symbols_recursive(children, depth + 1, lines);
        }
    }
}

fn symbol_kind_name(kind: SymbolKind) -> String {
    match kind {
        SymbolKind::File => t("lsp.symbol.file"),
        SymbolKind::Module => t("lsp.symbol.module"),
        SymbolKind::Namespace => t("lsp.symbol.namespace"),
        SymbolKind::Package => t("lsp.symbol.package"),
        SymbolKind::Class => t("lsp.symbol.class"),
        SymbolKind::Method => t("lsp.symbol.method"),
        SymbolKind::Property => t("lsp.symbol.property"),
        SymbolKind::Field => t("lsp.symbol.field"),
        SymbolKind::Constructor => t("lsp.symbol.constructor"),
        SymbolKind::Enum => t("lsp.symbol.enum"),
        SymbolKind::Interface => t("lsp.symbol.interface"),
        SymbolKind::Function => t("lsp.symbol.function"),
        SymbolKind::Variable => t("lsp.symbol.variable"),
        SymbolKind::Constant => t("lsp.symbol.constant"),
        SymbolKind::Struct => t("lsp.symbol.struct"),
        SymbolKind::Event => t("lsp.symbol.event"),
        SymbolKind::Operator => t("lsp.symbol.operator"),
        SymbolKind::TypeParameter => t("lsp.symbol.typeParameter"),
        _ => t("lsp.symbol.symbol"),
    }
}

fn format_definition_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let unknown = t("lsp.common.unknown");
                let uri = item
                    .get("uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let range = item.get("range");
                let line = range
                    .and_then(|r| r.get("start"))
                    .and_then(|s| s.get("line"))
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0);
                t_with_params(
                    "lsp.format.rawLocationEntry",
                    &[
                        ("path", &file_path_from_uri(uri)),
                        ("line", &(line + 1).to_string()),
                    ],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.definitionRawMultiple",
            &[
                ("count", &arr.len().to_string()),
                ("entries", &entries.join("\n")),
            ],
        )
    } else if let Some(uri) = result.get("uri").and_then(|v| v.as_str()) {
        let range = result.get("range");
        let line = range
            .and_then(|r| r.get("start"))
            .and_then(|s| s.get("line"))
            .and_then(|l| l.as_u64())
            .unwrap_or(0);
        t_with_params(
            "lsp.format.definitionRawSingle",
            &[
                ("path", &file_path_from_uri(uri)),
                ("line", &(line + 1).to_string()),
            ],
        )
    } else {
        t_with_params(
            "lsp.format.definitionRawFallback",
            &[("result", &result.to_string())],
        )
    }
}

fn format_references_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let unknown = t("lsp.common.unknown");
                let uri = item
                    .get("uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let range = item.get("range");
                let line = range
                    .and_then(|r| r.get("start"))
                    .and_then(|s| s.get("line"))
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0);
                t_with_params(
                    "lsp.format.rawLocationEntry",
                    &[
                        ("path", &file_path_from_uri(uri)),
                        ("line", &(line + 1).to_string()),
                    ],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.referencesRawMultiple",
            &[
                ("count", &arr.len().to_string()),
                ("entries", &entries.join("\n")),
            ],
        )
    } else {
        t_with_params(
            "lsp.format.referencesRawFallback",
            &[("result", &result.to_string())],
        )
    }
}

fn format_hover_raw(result: &serde_json::Value) -> String {
    if let Some(contents) = result.get("contents") {
        if let Some(_kind) = contents.get("kind").and_then(|v| v.as_str()) {
            if let Some(value) = contents.get("value").and_then(|v| v.as_str()) {
                return value.to_string();
            }
        }
        if let Some(text) = contents.as_str() {
            return text.to_string();
        }
    }
    t_with_params("lsp.format.hoverRaw", &[("result", &result.to_string())])
}

fn format_symbols_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let unknown = t("lsp.common.unknown");
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let kind = item.get("kind").and_then(|v| v.as_u64()).unwrap_or(0);
                let kind_name = raw_symbol_kind_name(kind);
                let range = item.get("range");
                let start_line = range
                    .and_then(|r| r.get("start"))
                    .and_then(|s| s.get("line"))
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0);
                let end_line = range
                    .and_then(|r| r.get("end"))
                    .and_then(|s| s.get("line"))
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0);
                t_with_params(
                    "lsp.format.symbolRawEntry",
                    &[
                        ("kind", &kind_name),
                        ("name", name),
                        ("startLine", &(start_line + 1).to_string()),
                        ("endLine", &(end_line + 1).to_string()),
                    ],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.symbolsList",
            &[("entries", &entries.join("\n"))],
        )
    } else {
        t_with_params(
            "lsp.format.symbolsListFallback",
            &[("result", &result.to_string())],
        )
    }
}

fn raw_symbol_kind_name(kind: u64) -> String {
    match kind {
        1 => t("lsp.symbol.file"),
        2 => t("lsp.symbol.module"),
        3 => t("lsp.symbol.namespace"),
        4 => t("lsp.symbol.package"),
        5 => t("lsp.symbol.class"),
        6 => t("lsp.symbol.method"),
        7 => t("lsp.symbol.property"),
        8 => t("lsp.symbol.field"),
        9 => t("lsp.symbol.constructor"),
        10 => t("lsp.symbol.enum"),
        11 => t("lsp.symbol.interface"),
        12 => t("lsp.symbol.function"),
        13 => t("lsp.symbol.variable"),
        14 => t("lsp.symbol.constant"),
        15 => t("lsp.symbol.string"),
        16 => t("lsp.symbol.number"),
        17 => t("lsp.symbol.boolean"),
        18 => t("lsp.symbol.array"),
        19 => t("lsp.symbol.object"),
        20 => t("lsp.symbol.key"),
        21 => t("lsp.symbol.null"),
        22 => t("lsp.symbol.enumMember"),
        23 => t("lsp.symbol.struct"),
        24 => t("lsp.symbol.event"),
        25 => t("lsp.symbol.operator"),
        26 => t("lsp.symbol.typeParameter"),
        _ => t("lsp.symbol.symbol"),
    }
}

fn format_call_hierarchy_items_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let unknown = t("lsp.common.unknown");
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let kind = item.get("kind").and_then(|v| v.as_u64()).unwrap_or(0);
                let kind_name = raw_symbol_kind_name(kind);
                let uri = item
                    .get("uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                t_with_params(
                    "lsp.format.callHierarchyEntry",
                    &[
                        ("kind", &kind_name),
                        ("name", name),
                        ("path", &file_path_from_uri(uri)),
                    ],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.callHierarchy",
            &[("entries", &entries.join("\n"))],
        )
    } else {
        t_with_params(
            "lsp.format.callHierarchyFallback",
            &[("result", &result.to_string())],
        )
    }
}

fn format_call_hierarchy_incoming_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let from = item.get("from");
                let unknown = t("lsp.common.unknown");
                let name = from
                    .and_then(|f| f.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let uri = from
                    .and_then(|f| f.get("uri"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                t_with_params(
                    "lsp.format.incomingCallEntry",
                    &[("name", name), ("path", &file_path_from_uri(uri))],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.incomingCalls",
            &[("entries", &entries.join("\n"))],
        )
    } else {
        t_with_params(
            "lsp.format.incomingCallsFallback",
            &[("result", &result.to_string())],
        )
    }
}

fn format_call_hierarchy_outgoing_raw(result: &serde_json::Value) -> String {
    if let Some(arr) = result.as_array() {
        let entries = arr
            .iter()
            .map(|item| {
                let to = item.get("to");
                let unknown = t("lsp.common.unknown");
                let name = to
                    .and_then(|f| f.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                let uri = to
                    .and_then(|f| f.get("uri"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(unknown.as_str());
                t_with_params(
                    "lsp.format.outgoingCallEntry",
                    &[("name", name), ("path", &file_path_from_uri(uri))],
                )
            })
            .collect::<Vec<_>>();
        t_with_params(
            "lsp.format.outgoingCalls",
            &[("entries", &entries.join("\n"))],
        )
    } else {
        t_with_params(
            "lsp.format.outgoingCallsFallback",
            &[("result", &result.to_string())],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_operation_from_str() {
        assert_eq!(
            LspOperation::from_str("goToDefinition"),
            Some(LspOperation::GoToDefinition)
        );
        assert_eq!(
            LspOperation::from_str("findReferences"),
            Some(LspOperation::FindReferences)
        );
        assert_eq!(LspOperation::from_str("hover"), Some(LspOperation::Hover));
        assert_eq!(
            LspOperation::from_str("documentSymbol"),
            Some(LspOperation::DocumentSymbol)
        );
        assert_eq!(
            LspOperation::from_str("workspaceSymbol"),
            Some(LspOperation::WorkspaceSymbol)
        );
        assert_eq!(
            LspOperation::from_str("goToImplementation"),
            Some(LspOperation::GoToImplementation)
        );
        assert_eq!(
            LspOperation::from_str("prepareCallHierarchy"),
            Some(LspOperation::PrepareCallHierarchy)
        );
        assert_eq!(
            LspOperation::from_str("incomingCalls"),
            Some(LspOperation::IncomingCalls)
        );
        assert_eq!(
            LspOperation::from_str("outgoingCalls"),
            Some(LspOperation::OutgoingCalls)
        );
        assert_eq!(LspOperation::from_str("unknown"), None);
    }

    #[test]
    fn all_operations_count() {
        assert_eq!(LspOperation::all_operations().len(), 9);
    }

    #[test]
    fn language_id_for_file() {
        let mut integrator = LspToolIntegrator::new(Duration::from_secs(30));
        integrator.register_default_servers();

        assert_eq!(
            integrator.language_id_for_file("test.rs"),
            Some("rust".to_string())
        );
        assert_eq!(
            integrator.language_id_for_file("test.ts"),
            Some("typescript".to_string())
        );
        assert_eq!(
            integrator.language_id_for_file("test.py"),
            Some("python".to_string())
        );
        assert_eq!(
            integrator.language_id_for_file("test.go"),
            Some("go".to_string())
        );
        assert_eq!(
            integrator.language_id_for_file("test.c"),
            Some("c".to_string())
        );
        assert_eq!(integrator.language_id_for_file("test.xyz"), None);
    }

    #[test]
    fn format_definition_raw_single() {
        let result = serde_json::json!({
            "uri": "file:///src/main.rs",
            "range": {
                "start": { "line": 0, "character": 3 },
                "end": { "line": 0, "character": 7 }
            }
        });
        let text = format_definition_raw(&result);
        assert!(text.contains("main.rs"));
        assert!(text.contains("行 1"));
    }

    #[test]
    fn format_definition_raw_array() {
        let result = serde_json::json!([
            { "uri": "file:///src/main.rs", "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } } },
            { "uri": "file:///src/lib.rs", "range": { "start": { "line": 5, "character": 0 }, "end": { "line": 5, "character": 4 } } }
        ]);
        let text = format_definition_raw(&result);
        assert!(text.contains("main.rs"));
        assert!(text.contains("lib.rs"));
    }

    #[test]
    fn test_format_symbols_raw() {
        let result = serde_json::json!([
            { "name": "main", "kind": 12, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 5, "character": 0 } } },
            { "name": "Config", "kind": 23, "range": { "start": { "line": 10, "character": 0 }, "end": { "line": 20, "character": 0 } } }
        ]);
        let text = format_symbols_raw(&result);
        assert!(text.contains("函数 main"));
        assert!(text.contains("结构体 Config"));
    }

    #[test]
    fn test_file_path_from_uri() {
        assert_eq!(file_path_from_uri("file:///src/main.rs"), "src/main.rs");
        assert_eq!(file_path_from_uri("other"), "other");
    }
}
