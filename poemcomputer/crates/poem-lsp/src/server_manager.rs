//! LSP Server Manager — 多语言 server 的注册、启动和请求分发。
//!
//! 该模块提供 `LspServerManager`，基于 `poem-lsp` 的 `LspTransport`/`LspClient`
//! 构建块，实现：
//! - 多语言 server 配置注册
//! - 按需启动 server 进程
//! - 文档同步（didOpen/didChange/didClose）
//! - 同步/异步请求执行
//!
//! 设计原则：
//! - Fail-closed：server 不可用时返回错误而非假数据
//! - 按需启动：首次请求某语言时才启动对应 server
//! - 生命周期管理：shutdown 时清理所有子进程
//!
//! # 线程安全
//!
//! 每个 server 实例使用独立的 `tokio::sync::Mutex<LspClient>` 保护，
//! 因为 `LspClient` 需要 `&mut self`。`LspServerManager` 本身通过
//! `Arc` 共享，可跨 tokio task 使用。

use crate::LspClient;
use crate::LspManagerState;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use tokio::sync::Mutex as AsyncMutex;

// ---------------------------------------------------------------------------
// 配置
// ---------------------------------------------------------------------------

/// 单个 LSP server 的配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerConfig {
    /// 语言标识符（如 "rust", "typescript", "python"）。
    pub language_id: String,
    /// server 可执行文件路径或命令名。
    pub command: String,
    /// 传递给 server 的命令行参数。
    pub args: Vec<String>,
    /// 该 server 处理的文件扩展名（如 ["rs"]）。
    pub extensions: Vec<String>,
    /// workspace 根目录 URI（用于初始化）。
    pub root_uri: Option<String>,
}

// ---------------------------------------------------------------------------
// 运行中 server 的状态
// ---------------------------------------------------------------------------

/// 一个正在运行的 LSP server 实例。
pub struct RunningServer {
    /// LSP 客户端（需要 &mut self，用 Mutex 保护）。
    client: AsyncMutex<Option<LspClient>>,
    /// 初始化状态。
    state: LspManagerState,
    /// Latest snapshots survive a failed connection and are replayed on restart.
    open_documents: HashMap<String, OpenDocument>,
    /// 原始配置。
    config: LspServerConfig,
}

#[derive(Clone)]
struct OpenDocument {
    language_id: String,
    text: String,
    version: i32,
}

impl RunningServer {
    /// 返回启动该实例时使用的不可变配置快照。
    pub fn config(&self) -> &LspServerConfig {
        &self.config
    }

    /// 获取 server 初始化状态名称。
    pub fn status_name(&self) -> &'static str {
        self.state.status_name()
    }

    /// 判断 server 是否已连接。
    pub fn is_connected(&self) -> bool {
        if !self.state.is_initialized() {
            return false;
        }
        // The manager serializes operations under its outer lock. An external
        // observation during an active client operation need not restart it.
        match self.client.try_lock() {
            Ok(mut client) => client.as_mut().is_some_and(LspClient::is_running),
            Err(_) => true,
        }
    }

    async fn fail_connection(&mut self, error: &crate::LspError) {
        if error.invalidates_connection() {
            self.client.lock().await.take();
            self.state.connection_failed(error.to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// LspServerManager
// ---------------------------------------------------------------------------

/// 多语言 LSP server 管理器。
///
/// 维护一组按语言注册的 server 配置，按需启动子进程，
/// 并将请求分发到正确的 server。
#[derive(Clone)]
pub struct LspServerManager {
    inner: Arc<AsyncMutex<LspServerManagerInner>>,
}

/// 内部可变状态。
struct LspServerManagerInner {
    /// 注册的 server 配置（按语言 ID 索引）。
    configs: HashMap<String, LspServerConfig>,
    /// 扩展名到语言 ID 的映射。
    extension_map: HashMap<String, String>,
    /// 已启动的 server 实例（按语言 ID 索引）。
    running: HashMap<String, RunningServer>,
}

impl LspServerManager {
    /// 创建空的 LspServerManager。
    pub fn new() -> Self {
        Self {
            inner: Arc::new(AsyncMutex::new(LspServerManagerInner {
                configs: HashMap::new(),
                extension_map: HashMap::new(),
                running: HashMap::new(),
            })),
        }
    }

    /// 注册一个语言 server 配置。
    pub async fn register(&self, config: LspServerConfig) {
        let lang_id = config.language_id.clone();
        for ext in &config.extensions {
            self.inner
                .lock()
                .await
                .extension_map
                .insert(ext.clone(), lang_id.clone());
        }
        self.inner.lock().await.configs.insert(lang_id, config);
    }

    /// 原子替换全部 server 配置；配置变化时关闭旧进程并重建扩展映射。
    pub async fn replace_configs(&self, configs: Vec<LspServerConfig>) -> bool {
        let next_configs = configs
            .into_iter()
            .map(|config| (config.language_id.clone(), config))
            .collect::<HashMap<_, _>>();
        let mut next_extensions = HashMap::new();
        for (language_id, config) in &next_configs {
            for extension in &config.extensions {
                next_extensions.insert(extension.clone(), language_id.clone());
            }
        }
        let running = {
            let mut inner = self.inner.lock().await;
            if inner.configs == next_configs && inner.extension_map == next_extensions {
                return false;
            }
            let running = std::mem::take(&mut inner.running);
            inner.configs = next_configs;
            inner.extension_map = next_extensions;
            running
        };
        shutdown_servers(running).await;
        true
    }

    /// 同步调用配置替换，供同步工具 registry 构建路径使用。
    pub fn replace_configs_sync(&self, configs: Vec<LspServerConfig>) -> Result<bool, String> {
        let manager = self.clone();
        std::thread::Builder::new()
            .name("poem-lsp-config".to_string())
            .spawn(move || {
                let runtime = persistent_sync_runtime()?.lock().map_err(|_| {
                    "persistent LSP runtime lock poisoned during config reload".to_string()
                })?;
                Ok(runtime.block_on(manager.replace_configs(configs)))
            })
            .map_err(|error| format!("failed to start LSP config thread: {error}"))?
            .join()
            .map_err(|_| "LSP config thread panicked".to_string())?
    }

    /// 根据文件路径查找对应的语言 ID。
    pub async fn language_for_file(&self, path: &Path) -> Option<String> {
        let ext = path.extension()?.to_str()?.to_string();
        self.inner.lock().await.extension_map.get(&ext).cloned()
    }

    /// 获取或启动文件对应的 server。
    ///
    /// 如果 server 尚未启动，则按需启动并初始化。
    /// Fail-closed：无法启动时返回错误。
    pub async fn ensure_server_for_file(&self, path: &Path) -> Result<(), String> {
        let lang_id = self
            .language_for_file(path)
            .await
            .ok_or_else(|| format!("no LSP server registered for file: {}", path.display()))?;

        self.ensure_started(&lang_id).await
    }

    /// 确保指定语言的 server 已启动并初始化。
    async fn ensure_started(&self, language_id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().await;

        // 获取配置
        let config = inner
            .configs
            .get(language_id)
            .ok_or_else(|| format!("no LSP server config for language: {language_id}"))?
            .clone();

        let server = inner
            .running
            .entry(language_id.to_string())
            .or_insert_with(|| RunningServer {
                client: AsyncMutex::new(None),
                state: LspManagerState::default(),
                open_documents: HashMap::new(),
                config: config.clone(),
            });
        if server.is_connected() {
            return Ok(());
        }
        server.client.lock().await.take();
        let generation = server
            .state
            .reinitialize()
            .or_else(|| server.state.initialize(false))
            .expect("a disconnected server can be initialized");
        let started = async {
            let args_refs: Vec<&str> = config.args.iter().map(String::as_str).collect();
            let mut client = LspClient::start_with_root_uri(
                &config.command,
                &args_refs,
                config.root_uri.as_deref(),
            )
            .await
            .map_err(|error| format!("failed to start LSP server '{language_id}': {error}"))?;
            let root_uri = config.root_uri.as_deref().unwrap_or("file:///");
            client
                .initialize(root_uri, "poem-lsp", env!("CARGO_PKG_VERSION"))
                .await
                .map_err(|error| format!("LSP initialize failed for {language_id}: {error}"))?;
            client.initialized().await.map_err(|error| {
                format!("LSP initialized notification failed for {language_id}: {error}")
            })?;
            for (uri, document) in &server.open_documents {
                client
                    .text_document_did_open_versioned(
                        uri,
                        &document.language_id,
                        document.version,
                        &document.text,
                    )
                    .await
                    .map_err(|error| format!("LSP document restore failed: {error}"))?;
            }
            Ok::<_, String>(client)
        }
        .await;
        match started {
            Ok(client) => {
                *server.client.lock().await = Some(client);
                server.state.complete_success(generation);
                Ok(())
            }
            Err(error) => {
                server.state.complete_failure(generation, error.clone());
                Err(error)
            }
        }
    }

    // -----------------------------------------------------------------------
    // 文档同步
    // -----------------------------------------------------------------------

    /// 通知 server 文档已打开。
    pub async fn did_open(
        &self,
        file_path: &Path,
        language_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let startup = self.ensure_server_for_file(file_path).await;

        let mut inner = self.inner.lock().await;
        let lang = inner
            .extension_map
            .get(file_path.extension().and_then(|e| e.to_str()).unwrap_or(""))
            .cloned()
            .ok_or_else(|| "language not found".to_string())?;

        let server = inner
            .running
            .get_mut(&lang)
            .ok_or_else(|| "server not running".to_string())?;

        let uri = path_to_uri(file_path);
        let previous = server.open_documents.get(&uri);
        let version = previous.map_or(1, |document| document.version.saturating_add(1));
        let already_open = previous.is_some();
        server.open_documents.insert(
            uri.clone(),
            OpenDocument {
                language_id: language_id.to_string(),
                text: text.to_string(),
                version,
            },
        );
        // Keep the requested document even if startup failed, so a later
        // successful startup can restore it without another editor event.
        startup?;
        let mut client_opt = server.client.lock().await;
        let client = client_opt
            .as_mut()
            .ok_or_else(|| "client not available".to_string())?;
        let result = if already_open {
            client.text_document_did_change(&uri, version, text).await
        } else {
            client
                .text_document_did_open_versioned(&uri, language_id, version, text)
                .await
        };
        drop(client_opt);
        if let Err(error) = result {
            server.fail_connection(&error).await;
            return Err(format!("LSP didOpen failed: {error}"));
        }
        Ok(())
    }

    /// 通知 server 文档内容已变更。
    pub async fn did_change(&self, file_path: &Path, text: &str) -> Result<(), String> {
        let startup = self.ensure_server_for_file(file_path).await;
        let mut inner = self.inner.lock().await;
        let lang = inner
            .extension_map
            .get(file_path.extension().and_then(|e| e.to_str()).unwrap_or(""))
            .cloned()
            .ok_or_else(|| "language not found".to_string())?;

        let server = inner
            .running
            .get_mut(&lang)
            .ok_or_else(|| "server not running".to_string())?;

        let uri = path_to_uri(file_path);
        let document = server
            .open_documents
            .get_mut(&uri)
            .ok_or_else(|| "LSP document is not open".to_string())?;
        document.text = text.to_string();
        document.version = document.version.saturating_add(1);
        let version = document.version;
        startup?;
        let mut client_opt = server.client.lock().await;
        let client = client_opt
            .as_mut()
            .ok_or_else(|| "client not available".to_string())?;

        let result = client.text_document_did_change(&uri, version, text).await;
        drop(client_opt);
        if let Err(error) = result {
            server.fail_connection(&error).await;
            return Err(format!("LSP didChange failed: {error}"));
        }

        Ok(())
    }

    /// 通知 server 文档已关闭。
    pub async fn did_close(&self, file_path: &Path) -> Result<(), String> {
        let mut inner = self.inner.lock().await;
        let lang = inner
            .extension_map
            .get(file_path.extension().and_then(|e| e.to_str()).unwrap_or(""))
            .cloned()
            .ok_or_else(|| "language not found".to_string())?;

        let server = inner
            .running
            .get_mut(&lang)
            .ok_or_else(|| "server not running".to_string())?;

        let uri = path_to_uri(file_path);
        // A closed document must not be replayed after a transport failure.
        if server.open_documents.remove(&uri).is_none() || !server.is_connected() {
            return Ok(());
        }
        let mut client_opt = server.client.lock().await;
        let client = client_opt
            .as_mut()
            .ok_or_else(|| "client not available".to_string())?;

        let result = client.text_document_did_close(&uri).await;
        drop(client_opt);
        if let Err(error) = result {
            server.fail_connection(&error).await;
            return Err(format!("LSP didClose failed: {error}"));
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 请求执行
    // -----------------------------------------------------------------------

    /// 异步执行 LSP 请求。
    pub async fn execute_async(
        &self,
        file_path: &Path,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.execute_async_with_diagnostics(file_path, method, params)
            .await
            .map(|(response, _)| response)
    }

    /// Return only notifications observed while reading actual server responses.
    pub async fn execute_async_with_diagnostics(
        &self,
        file_path: &Path,
        method: &str,
        params: serde_json::Value,
    ) -> Result<(serde_json::Value, Vec<crate::LspDiagnosticDelivery>), String> {
        self.ensure_server_for_file(file_path).await?;

        let mut inner = self.inner.lock().await;
        let lang = inner
            .extension_map
            .get(file_path.extension().and_then(|e| e.to_str()).unwrap_or(""))
            .cloned()
            .ok_or_else(|| "language not found".to_string())?;

        let server = inner
            .running
            .get_mut(&lang)
            .ok_or_else(|| "server not running".to_string())?;

        let mut client_opt = server.client.lock().await;
        let client = client_opt
            .as_mut()
            .ok_or_else(|| "client not available".to_string())?;

        let response = client.request(method, params).await;
        let diagnostics = client.take_diagnostics(&lang);
        drop(client_opt);
        match response {
            Ok(response) => Ok((response, diagnostics)),
            Err(error) => {
                // Do not retry the failed request: it may have changed state.
                // The next request starts a fresh client and restores documents.
                server.fail_connection(&error).await;
                Err(format!("LSP request failed: {error}"))
            }
        }
    }

    /// 同步执行 LSP 请求（使用 tokio runtime）。
    ///
    /// 适用于无法在 async 上下文中调用的场景（如 `LspToolProvider::execute_lsp()`）。
    pub fn execute_sync(
        &self,
        file_path: &Path,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.execute_sync_with_diagnostics(file_path, method, params)
            .map(|(response, _)| response)
    }

    pub fn execute_sync_with_diagnostics(
        &self,
        file_path: &Path,
        method: &str,
        params: serde_json::Value,
    ) -> Result<(serde_json::Value, Vec<crate::LspDiagnosticDelivery>), String> {
        let manager = self.clone();
        let file_path = file_path.to_path_buf();
        let method = method.to_string();
        std::thread::Builder::new()
            .name("poem-lsp-request".to_string())
            .spawn(move || {
                let runtime = persistent_sync_runtime()?.lock().map_err(|_| {
                    "persistent LSP runtime lock poisoned during request".to_string()
                })?;
                runtime
                    .block_on(manager.execute_async_with_diagnostics(&file_path, &method, params))
            })
            .map_err(|error| format!("failed to start LSP request thread: {error}"))?
            .join()
            .map_err(|_| "LSP request thread panicked".to_string())?
    }

    /// 关闭所有 server。
    pub async fn shutdown_all(&self) {
        let running = std::mem::take(&mut self.inner.lock().await.running);
        shutdown_servers(running).await;
    }

    /// 获取所有已注册语言的状态信息。
    pub async fn status(&self) -> Vec<(String, &'static str)> {
        let inner = self.inner.lock().await;
        let mut result = Vec::new();
        for (lang_id, config) in &inner.configs {
            let status = if let Some(server) = inner.running.get(lang_id) {
                if server.status_name() == "success" && !server.is_connected() {
                    "disconnected"
                } else {
                    server.status_name()
                }
            } else {
                "not-started"
            };
            result.push((config.command.clone(), status));
        }
        result
    }
}

fn persistent_sync_runtime() -> Result<&'static StdMutex<tokio::runtime::Runtime>, String> {
    static RUNTIME: OnceLock<Result<StdMutex<tokio::runtime::Runtime>, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map(StdMutex::new)
                .map_err(|error| format!("failed to create persistent LSP runtime: {error}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

async fn shutdown_servers(running: HashMap<String, RunningServer>) {
    for (language_id, server) in running {
        let mut client = server.client.lock().await;
        if let Some(mut client) = client.take()
            && let Err(error) = client.shutdown().await
        {
            tracing::warn!(language_id, error = %error, "LSP server shutdown failed");
        }
    }
}

impl Default for LspServerManager {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 辅助函数
// ---------------------------------------------------------------------------

/// 将文件路径转换为 file:// URI（使用 `url` crate，正确处理编码与 Windows 盘符）。
///
/// 相对路径或无法转换的路径退回到空的 `file:///`，调用方只会传入绝对路径。
fn path_to_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|()| "file:///".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_to_uri_converts_correctly() {
        // Unix 风格
        #[cfg(unix)]
        assert_eq!(
            path_to_uri(Path::new("/home/user/src/main.rs")),
            "file:///home/user/src/main.rs"
        );
    }

    #[test]
    fn path_to_uri_percent_encodes_spaces() {
        #[cfg(unix)]
        assert_eq!(
            path_to_uri(Path::new("/home/user/my proj/main.rs")),
            "file:///home/user/my%20proj/main.rs"
        );
    }

    #[test]
    fn lsp_server_config_clones() {
        let config = LspServerConfig {
            language_id: "rust".to_string(),
            command: "rust-analyzer".to_string(),
            args: vec![],
            extensions: vec!["rs".to_string()],
            root_uri: Some("file:///home/user/project".to_string()),
        };
        let cloned = config.clone();
        assert_eq!(cloned.language_id, "rust");
        assert_eq!(cloned.command, "rust-analyzer");
    }

    #[tokio::test]
    async fn manager_registers_config_and_resolves_language() {
        let manager = LspServerManager::new();
        manager
            .register(LspServerConfig {
                language_id: "rust".to_string(),
                command: "rust-analyzer".to_string(),
                args: vec![],
                extensions: vec!["rs".to_string()],
                root_uri: None,
            })
            .await;

        let lang = manager.language_for_file(Path::new("src/main.rs")).await;
        assert_eq!(lang, Some("rust".to_string()));

        let lang = manager.language_for_file(Path::new("src/main.ts")).await;
        assert_eq!(lang, None);
    }
}
