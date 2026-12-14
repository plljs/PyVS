//! LSP 传输层。
//!
//! 提供通过 stdio 与 LSP 服务器进程通信的能力。
//! 参考 TS services/lsp/LSPClient.ts 的设计。
//!
//! 设计原则：
//! - **真实的进程通信**：使用 tokio::process spawn 子进程
//! - **LSP 协议合规**：Content-Length 头 + JSON body
//! - **异步友好**：支持 tokio runtime

use crate::LspError;
use poem_i18n::{t, t_with_params};
#[cfg(windows)]
use poem_sandbox::windows_stdio_sandbox::WindowsWorkspaceProcess as Child;
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(not(windows))]
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
#[cfg(windows)]
type ChildStdin = tokio::fs::File;
#[cfg(windows)]
type ChildStdout = tokio::fs::File;
use tokio::time::timeout;

/// Unix 上把 LSP 服务器放进独立进程组，transport 释放时终止整棵进程树。
#[cfg(unix)]
struct LspProcessGroupGuard {
    process_group_id: i32,
}

#[cfg(unix)]
impl Drop for LspProcessGroupGuard {
    fn drop(&mut self) {
        if self.process_group_id > 0 {
            unsafe {
                // 先探测进程组是否仍存在，避免 PID 复用时误伤无关进程组。
                let target = -self.process_group_id;
                if libc::kill(target, 0) == 0 {
                    let _ = libc::kill(target, libc::SIGKILL);
                }
            }
        }
    }
}

/// LSP 传输层。
///
/// 管理与 LSP 服务器进程的 stdio 通信。
pub struct LspTransport {
    /// 子进程。
    process: Child,
    /// 标准输入。
    stdin: ChildStdin,
    /// 请求 ID 计数器。
    next_id: i64,
    /// Unix 进程组守卫：transport 释放时终止整棵进程树。
    #[cfg(unix)]
    _process_group: LspProcessGroupGuard,
}

impl LspTransport {
    /// 启动 LSP 服务器进程。
    ///
    /// `command` 是可执行文件路径；`args` 是命令行参数。
    ///
    /// # Example
    /// ```ignore
    /// let transport = LspTransport::spawn("rust-analyzer", &[]).await?;
    /// ```
    pub async fn spawn(command: &str, args: &[&str]) -> Result<Self, LspError> {
        let workspace = std::env::current_dir().map_err(|error| LspError::InvalidInput {
            reason: error.to_string(),
        })?;
        Self::spawn_in_workspace(command, args, &workspace).await
    }

    async fn spawn_in_workspace(
        command: &str,
        args: &[&str],
        workspace: &std::path::Path,
    ) -> Result<Self, LspError> {
        #[cfg(windows)]
        let spawned = {
            let mut request = poem_sandbox::WindowsLaunchRequest::new(command)
                .with_args(args.iter().copied())
                .with_cwd(workspace)
                .with_stdin_pipe(true);
            request.cpu_time_limit_ms = 0;
            request.max_job_memory_bytes = 0;
            Child::spawn(
                request,
                poem_sandbox::FsPolicy {
                    level: poem_sandbox::FsAccessLevel::ReadWrite,
                    readable_roots: vec![],
                    writable_roots: vec![],
                },
            )
            .map_err(std::io::Error::other)
        };
        #[cfg(not(windows))]
        let spawned = {
            let mut cmd = Command::new(command);
            cmd.args(args)
                .current_dir(workspace)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()) // LSP 服务器通常不使用 stderr
                .kill_on_drop(true); // 进程在 transport drop 时自动终止
            #[cfg(unix)]
            cmd.process_group(0);

            cmd.spawn()
        };
        let mut process = spawned.map_err(|e| LspError::InvalidInput {
            reason: t_with_params(
                "lsp.transport.spawnFailed",
                &[("command", command), ("error", &e.to_string())],
            ),
        })?;
        #[cfg(unix)]
        let process_group_id = process.id().map(|id| id as i32).unwrap_or(0);

        let stdin = process.stdin.take().ok_or_else(|| LspError::InvalidInput {
            reason: t("lsp.transport.stdinUnavailable"),
        })?;
        #[cfg(windows)]
        let stdin = tokio::fs::File::from_std(stdin);
        #[cfg(windows)]
        if let Some(stderr) = process.stderr.take() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(
                    &mut tokio::fs::File::from_std(stderr),
                    &mut tokio::io::sink(),
                )
                .await;
            });
        }

        // Leave the pipe owned by the child so LspClient::start can take it.
        let _stdout = process
            .stdout
            .as_ref()
            .ok_or_else(|| LspError::InvalidInput {
                reason: t("lsp.transport.stdoutUnavailable"),
            })?;

        Ok(Self {
            process,
            stdin,
            next_id: 1,
            #[cfg(unix)]
            _process_group: LspProcessGroupGuard { process_group_id },
        })
    }

    /// 发送 JSON-RPC 请求。
    ///
    /// 返回请求 ID，可用于匹配响应。
    pub async fn send_request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<i64, LspError> {
        let id = self.next_id;
        self.next_id += 1;

        let message = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });

        self.send_message(&message).await?;
        Ok(id)
    }

    /// 发送 JSON-RPC 通知（无响应）。
    pub async fn send_notification(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<(), LspError> {
        let message = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });

        self.send_message(&message).await
    }

    /// 发送原始 JSON 消息。
    ///
    /// 使用 LSP Content-Length 头格式。
    async fn send_message(&mut self, message: &serde_json::Value) -> Result<(), LspError> {
        let content = serde_json::to_string(message).map_err(|e| LspError::InvalidInput {
            reason: t_with_params(
                "lsp.transport.jsonSerializeFailed",
                &[("error", &e.to_string())],
            ),
        })?;

        let header = format!("Content-Length: {}\r\n\r\n", content.len());
        self.stdin
            .write_all(header.as_bytes())
            .await
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params(
                    "lsp.transport.writeHeaderFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        self.stdin
            .write_all(content.as_bytes())
            .await
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params(
                    "lsp.transport.writeContentFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        self.stdin
            .flush()
            .await
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params("lsp.transport.flushFailed", &[("error", &e.to_string())]),
            })?;

        Ok(())
    }

    /// 等待进程退出。
    ///
    /// 返回退出码。
    pub async fn wait(&mut self) -> Result<Option<i32>, LspError> {
        self.process
            .wait()
            .await
            .map(|status| status.code())
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params("lsp.transport.waitFailed", &[("error", &e.to_string())]),
            })
    }

    /// 检查进程是否仍在运行。
    ///
    /// 同时通过 `try_wait` 回收已退出的子进程，避免僵尸进程残留。
    pub fn is_running(&mut self) -> bool {
        self.process
            .try_wait()
            .map(|opt| opt.is_none())
            .unwrap_or(false)
    }

    /// 终止进程。
    pub fn kill(&mut self) -> Result<(), LspError> {
        self.process
            .start_kill()
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params("lsp.transport.killFailed", &[("error", &e.to_string())]),
            })
    }
}

impl Drop for LspTransport {
    /// transport 释放时终止子进程并回收其退出状态（reap），
    /// 避免已退出的服务器在 Unix 上以僵尸进程形式残留。
    fn drop(&mut self) {
        let _ = self.process.start_kill();
        let _ = self.process.try_wait();
    }
}

/// LSP 消息读取器。
///
/// 从 LSP 服务器的 stdout 读取 JSON-RPC 消息。
pub struct LspMessageReader<R: AsyncRead + Unpin> {
    reader: BufReader<R>,
    buffer: String,
}

impl<R: AsyncRead + Unpin> LspMessageReader<R> {
    /// 创建新的消息读取器。
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            buffer: String::new(),
        }
    }

    /// 读取下一条消息。
    ///
    /// 解析 Content-Length 头并读取对应长度的 JSON 内容。
    pub async fn read_message(&mut self) -> Result<Option<serde_json::Value>, LspError> {
        // 读取 Content-Length 头
        let content_length = self.read_content_length().await?;

        // 读取 JSON 内容
        let mut content = vec![0u8; content_length];
        self.reader
            .read_exact(&mut content)
            .await
            .map_err(|e| LspError::InvalidInput {
                reason: t_with_params(
                    "lsp.transport.readContentFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        let json_str = String::from_utf8(content).map_err(|e| LspError::InvalidInput {
            reason: t_with_params("lsp.transport.contentNotUtf8", &[("error", &e.to_string())]),
        })?;

        let value: serde_json::Value =
            serde_json::from_str(&json_str).map_err(|e| LspError::InvalidInput {
                reason: t_with_params(
                    "lsp.transport.jsonParseFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        Ok(Some(value))
    }

    /// 读取 Content-Length 头。
    async fn read_content_length(&mut self) -> Result<usize, LspError> {
        let mut content_length = None;
        let mut header_bytes = 0usize;
        loop {
            self.buffer.clear();
            let bytes_read = self.reader.read_line(&mut self.buffer).await.map_err(|e| {
                LspError::InvalidInput {
                    reason: t_with_params(
                        "lsp.transport.readHeaderFailed",
                        &[("error", &e.to_string())],
                    ),
                }
            })?;

            if bytes_read == 0 {
                return Err(LspError::InvalidInput {
                    reason: t("lsp.transport.connectionClosed"),
                });
            }
            header_bytes = header_bytes.saturating_add(bytes_read);
            if header_bytes > 16_384 {
                return Err(LspError::InvalidInput {
                    reason: "LSP headers exceed 16 KiB".into(),
                });
            }

            let line = self.buffer.trim();
            if line.is_empty() {
                return content_length.ok_or_else(|| LspError::InvalidInput {
                    reason: "Missing LSP Content-Length header".into(),
                });
            }
            let (name, value) = line.split_once(':').ok_or_else(|| LspError::InvalidInput {
                reason: "Malformed LSP header".into(),
            })?;
            if name.eq_ignore_ascii_case("Content-Length") {
                if content_length.is_some() {
                    return Err(LspError::InvalidInput {
                        reason: "Duplicate LSP Content-Length header".into(),
                    });
                }
                let length = value
                    .trim()
                    .parse::<usize>()
                    .map_err(|e| LspError::InvalidInput {
                        reason: t_with_params(
                            "lsp.transport.parseContentLengthFailed",
                            &[("error", &e.to_string())],
                        ),
                    })?;
                if length == 0 || length > 16 * 1024 * 1024 {
                    return Err(LspError::InvalidInput {
                        reason: "LSP body length must be between 1 byte and 16 MiB".into(),
                    });
                }
                content_length = Some(length);
            }
        }
    }
}

/// LSP 客户端。
///
/// 封装传输层，提供高层 API。
pub struct LspClient {
    transport: LspTransport,
    reader: Option<LspMessageReader<ChildStdout>>,
    diagnostics: crate::incoming_diagnostics::IncomingDiagnostics,
}

impl LspClient {
    /// Probe the actual child process instead of its initialization snapshot.
    pub fn is_running(&mut self) -> bool {
        self.transport.is_running()
    }

    /// 启动 LSP 客户端。
    pub async fn start(command: &str, args: &[&str]) -> Result<Self, LspError> {
        Self::start_with_root_uri(command, args, None).await
    }

    pub async fn start_with_root_uri(
        command: &str,
        args: &[&str],
        root_uri: Option<&str>,
    ) -> Result<Self, LspError> {
        let workspace = match root_uri {
            Some(uri) => url::Url::parse(uri)
                .ok()
                .and_then(|url| url.to_file_path().ok())
                .ok_or_else(|| LspError::InvalidInput {
                    reason: "LSP workspace root must be a local file URI".into(),
                })?,
            None => std::env::current_dir().map_err(|error| LspError::InvalidInput {
                reason: error.to_string(),
            })?,
        };
        let mut transport = LspTransport::spawn_in_workspace(command, args, &workspace).await?;

        // 获取 stdout 用于读取响应
        let stdout = transport
            .process
            .stdout
            .take()
            .ok_or_else(|| LspError::InvalidInput {
                reason: t("lsp.transport.stdoutUnavailable"),
            })?;
        #[cfg(windows)]
        let stdout = tokio::fs::File::from_std(stdout);

        Ok(Self {
            transport,
            reader: Some(LspMessageReader::new(stdout)),
            diagnostics: Default::default(),
        })
    }

    /// 发送初始化请求。
    pub async fn initialize(
        &mut self,
        root_uri: &str,
        client_name: &str,
        client_version: &str,
    ) -> Result<serde_json::Value, LspError> {
        let params = serde_json::json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "capabilities": {
                "textDocument": {
                    "completion": { "completionItem": { "snippetSupport": true } },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "definition": { "linkSupport": true },
                    "references": {},
                    "diagnostic": {}
                }
            },
            "clientInfo": {
                "name": client_name,
                "version": client_version
            }
        });

        let id = self.transport.send_request("initialize", params).await?;
        self.read_response_for(Some(id)).await
    }

    /// 发送初始化完成通知。
    pub async fn initialized(&mut self) -> Result<(), LspError> {
        self.transport
            .send_notification("initialized", serde_json::json!({}))
            .await
    }

    /// 发送文本文件打开通知。
    pub async fn text_document_did_open(
        &mut self,
        uri: &str,
        language_id: &str,
        text: &str,
    ) -> Result<(), LspError> {
        self.text_document_did_open_versioned(uri, language_id, 1, text)
            .await
    }

    pub(crate) async fn text_document_did_open_versioned(
        &mut self,
        uri: &str,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> Result<(), LspError> {
        let params = serde_json::json!({
            "textDocument": {
                "uri": uri,
                "languageId": language_id,
                "version": version,
                "text": text
            }
        });

        self.transport
            .send_notification("textDocument/didOpen", params)
            .await
    }

    /// 发送文本文件变更通知（full sync 模式）。
    pub async fn text_document_did_change(
        &mut self,
        uri: &str,
        version: i32,
        text: &str,
    ) -> Result<(), LspError> {
        let params = serde_json::json!({
            "textDocument": {
                "uri": uri,
                "version": version
            },
            "contentChanges": [{
                "text": text
            }]
        });

        self.transport
            .send_notification("textDocument/didChange", params)
            .await
    }

    /// 发送文本文件关闭通知。
    pub async fn text_document_did_close(&mut self, uri: &str) -> Result<(), LspError> {
        let params = serde_json::json!({
            "textDocument": { "uri": uri }
        });

        self.transport
            .send_notification("textDocument/didClose", params)
            .await
    }

    /// 发送任意 JSON-RPC 请求并读取响应。
    ///
    /// 返回 server 的响应内容。
    pub async fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, LspError> {
        let id = self.transport.send_request(method, params).await?;
        self.read_response_for(Some(id)).await
    }

    /// 发送任意 JSON-RPC 通知（无响应）。
    pub async fn notify(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<(), LspError> {
        self.transport.send_notification(method, params).await
    }

    /// 请求代码补全。
    pub async fn text_document_completion(
        &mut self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<serde_json::Value, LspError> {
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character }
        });

        let id = self
            .transport
            .send_request("textDocument/completion", params)
            .await?;
        self.read_response_for(Some(id)).await
    }

    /// 读取响应。
    pub async fn read_response(&mut self) -> Result<serde_json::Value, LspError> {
        self.read_response_for(None).await
    }

    pub fn take_diagnostics(&mut self, server: &str) -> Vec<crate::LspDiagnosticDelivery> {
        self.diagnostics.take(server)
    }

    async fn read_response_for(
        &mut self,
        expected_id: Option<i64>,
    ) -> Result<serde_json::Value, LspError> {
        let reader = self.reader.as_mut().ok_or_else(|| LspError::InvalidInput {
            reason: t("lsp.transport.readerUnavailable"),
        })?;
        timeout(
            Duration::from_secs(30),
            read_matching_response(reader, &mut self.diagnostics, expected_id),
        )
        .await
        .map_err(|_| LspError::TimedOut)?
    }

    /// 关闭客户端。
    pub async fn shutdown(&mut self) -> Result<(), LspError> {
        let _id = self
            .transport
            .send_request("shutdown", serde_json::json!({}))
            .await?;
        self.transport
            .send_notification("exit", serde_json::json!({}))
            .await?;
        self.transport.kill()
    }
}

async fn read_matching_response<R: AsyncRead + Unpin>(
    reader: &mut LspMessageReader<R>,
    diagnostics: &mut crate::incoming_diagnostics::IncomingDiagnostics,
    expected_id: Option<i64>,
) -> Result<serde_json::Value, LspError> {
    // Bound both total wait (caller) and notification volume. Notifications
    // cannot complete a request or reset its timeout indefinitely.
    for _ in 0..128 {
        let response = reader
            .read_message()
            .await?
            .ok_or_else(|| LspError::InvalidInput {
                reason: t("lsp.transport.connectionClosed"),
            })?;
        if response["jsonrpc"] != "2.0" {
            return Err(LspError::InvalidInput {
                reason: "Invalid LSP JSON-RPC version".into(),
            });
        }
        if response.get("method").is_some() {
            if response.get("id").is_some() {
                return Err(LspError::InvalidInput {
                    reason: "Server-initiated LSP requests are not supported by this client".into(),
                });
            }
            diagnostics.observe(&response);
            continue;
        }
        if response.get("id").is_none_or(serde_json::Value::is_null)
            || expected_id.is_some_and(|id| response["id"].as_i64() != Some(id))
        {
            return Err(LspError::InvalidInput {
                reason: "Unexpected LSP response ID".into(),
            });
        }
        if let Some(error) = response.get("error") {
            let code = error.get("code").and_then(serde_json::Value::as_i64);
            let message = error.get("message").and_then(serde_json::Value::as_str);
            let (Some(code), Some(message)) = (code, message) else {
                return Err(LspError::InvalidInput {
                    reason: "Malformed LSP error response".into(),
                });
            };
            return Err(LspError::ServerError {
                code,
                message: message.to_string(),
            });
        }
        if response.get("result").is_none() {
            return Err(LspError::InvalidInput {
                reason: "LSP response has no result".into(),
            });
        }
        return Ok(response);
    }
    Err(LspError::InvalidInput {
        reason: "LSP notification limit exceeded while awaiting response".into(),
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn prompt_lsp_framing_handles_optional_headers_and_rejects_ambiguous_lengths() {
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":"诊断"}).to_string();
        for headers in [
            format!(
                "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n",
                body.len()
            ),
            format!(
                "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n",
                body.len()
            ),
        ] {
            let bytes = format!("{headers}\r\n{body}").into_bytes();
            let mut reader = super::LspMessageReader::new(bytes.as_slice());
            assert_eq!(
                reader.read_message().await.unwrap().unwrap()["result"],
                "诊断"
            );
        }
        for headers in [
            "Content-Length: 1\r\nContent-Length: 1\r\n",
            "Content-Length: 16777217\r\n",
            "Content-Type: application/json\r\n",
        ] {
            let bytes = format!("{headers}\r\n{{}}").into_bytes();
            let mut reader = super::LspMessageReader::new(bytes.as_slice());
            assert!(reader.read_message().await.is_err());
        }
    }
    async fn diagnostic_wire(
        messages: Vec<serde_json::Value>,
        expected_id: i64,
    ) -> (
        Result<serde_json::Value, crate::LspError>,
        crate::incoming_diagnostics::IncomingDiagnostics,
    ) {
        use tokio::io::AsyncWriteExt;
        let (input, mut output) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            for message in messages {
                let body = message.to_string();
                if output
                    .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut reader = super::LspMessageReader::new(input);
        let mut diagnostics = crate::incoming_diagnostics::IncomingDiagnostics::default();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            super::read_matching_response(&mut reader, &mut diagnostics, Some(expected_id)),
        )
        .await
        .unwrap();
        drop(reader);
        writer.await.unwrap();
        (result, diagnostics)
    }
    #[tokio::test]
    async fn prompt_lsp_wire_notifications_do_not_complete_the_pending_request() {
        let notice = serde_json::json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///workspace/main.rs","diagnostics":[{"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":3}},"severity":1,"message":"real diagnostic"}]}});
        let response =
            serde_json::json!({"jsonrpc":"2.0","id":77,"result":{"contents":"actual hover"}});
        let (actual, mut diagnostics) = diagnostic_wire(vec![notice, response.clone()], 77).await;
        assert_eq!(actual.unwrap(), response);
        let delivered = diagnostics.take("rust");
        assert_eq!(
            delivered[0].files[0].diagnostics[0].message,
            "real diagnostic"
        );
        assert!(diagnostics.take("rust").is_empty());
    }
    #[tokio::test]
    async fn prompt_lsp_wire_rejects_wrong_ids_requests_and_notification_floods() {
        for frame in [
            serde_json::json!({"jsonrpc":"2.0","id":78,"result":null}),
            serde_json::json!({"jsonrpc":"2.0","id":77,"method":"workspace/configuration","params":{}}),
            serde_json::json!({"jsonrpc":"1.0","id":77,"result":null}),
            serde_json::json!({"jsonrpc":"2.0","id":77,"error":{"code":-1,"message":"real failure"}}),
        ] {
            assert!(diagnostic_wire(vec![frame], 77).await.0.is_err());
        }
        let notices = vec![
            serde_json::json!({"jsonrpc":"2.0","method":"window/logMessage","params":{}});
            129
        ];
        let error = diagnostic_wire(notices, 77)
            .await
            .0
            .unwrap_err()
            .to_string();
        assert!(error.contains("notification limit"), "{error}");
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn workspace_stdio_process_preserves_lsp_protocol() {
        let workspace = tempfile::tempdir().unwrap();
        let uri = url::Url::from_directory_path(workspace.path()).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}"#;
        std::fs::write(
            workspace.path().join("response.txt"),
            format!("Content-Length: {}\r\n\r\n{body}", body.len()),
        )
        .unwrap();
        let command = "type response.txt & set /p input=&set /p input=&set /p input=";
        let mut client = super::LspClient::start_with_root_uri(
            "cmd.exe",
            &["/D", "/C", command],
            Some(uri.as_str()),
        )
        .await
        .unwrap();
        let response = client
            .initialize(uri.as_str(), "fixture", "1")
            .await
            .unwrap();
        assert_eq!(response["id"], 1);
        assert_eq!(response["result"]["capabilities"], serde_json::json!({}));
        client.transport.kill().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), client.transport.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(!client.transport.is_running());
    }

    #[test]
    fn content_length_parser() {
        // 测试 Content-Length 解析逻辑（单元测试不需要实际进程）
        let header = "Content-Length: 42\r\n";
        let length: Option<usize> = header
            .strip_prefix("Content-Length: ")
            .and_then(|s| s.trim().parse().ok());
        assert_eq!(length, Some(42));
    }

    #[test]
    fn json_rpc_request_format() {
        let message = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        });
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], 1);
        assert_eq!(message["method"], "initialize");
    }

    #[test]
    fn json_rpc_notification_format() {
        let message = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        });
        assert!(message.get("id").is_none());
        assert_eq!(message["method"], "initialized");
    }
}
