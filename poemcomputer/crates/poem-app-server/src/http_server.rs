//! Minimal TCP HTTP/1.1 server for the local MemOS compatibility adapter.
//!
//! Optional Bearer authentication and per-client-IP admission are enforced before routing.

use crate::http_memory_api::{HttpMethod, HttpRequest, MemOsHttpAdapter};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Default)]
pub struct HttpServerConfig {
    pub bearer_token: Option<String>,
    pub requests_per_minute: Option<u32>,
    pub principal: Option<HttpPrincipal>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HttpPrincipal {
    #[serde(alias = "workspace_id")]
    pub workspace_id: String,
    #[serde(default, alias = "user_id")]
    pub user_id: Option<String>,
    #[serde(default, alias = "agent_id")]
    pub agent_id: Option<String>,
    #[serde(alias = "cube_ids")]
    pub cube_ids: Vec<String>,
}

impl HttpServerConfig {
    pub fn from_environment() -> Result<Self, String> {
        let config = Self {
            bearer_token: std::env::var("MEMOS_AUTH_TOKEN")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    std::env::var("MEMOS_API_KEY")
                        .ok()
                        .filter(|value| !value.trim().is_empty())
                }),
            requests_per_minute: std::env::var("MEMOS_RATE_LIMIT_PER_MINUTE")
                .ok()
                .map(|value| {
                    value
                        .parse()
                        .map_err(|_| "invalid MEMOS_RATE_LIMIT_PER_MINUTE".to_owned())
                })
                .transpose()?,
            principal: std::env::var("MEMOS_AUTH_PRINCIPAL")
                .ok()
                .map(|text| {
                    serde_json::from_str(&text)
                        .map_err(|_| "invalid MEMOS_AUTH_PRINCIPAL".to_owned())
                })
                .transpose()?,
        };
        config.validate()?;
        Ok(config)
    }
    fn validate(&self) -> Result<(), String> {
        if let Some(p) = &self.principal {
            if self
                .bearer_token
                .as_ref()
                .is_none_or(|s| s.trim().is_empty())
                || p.workspace_id.trim().is_empty()
                || p.workspace_id.chars().any(char::is_control)
                || (p.user_id.is_none() && p.agent_id.is_none())
                || p.cube_ids.is_empty()
                || p.cube_ids
                    .iter()
                    .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
                || [&p.user_id, &p.agent_id]
                    .into_iter()
                    .flatten()
                    .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
            {
                return Err("HTTP principal requires a Bearer token, workspace, actor and nonempty cube IDs".into());
            }
        }
        Ok(())
    }
}

pub struct MemOsHttpServer {
    listener: TcpListener,
    adapter: MemOsHttpAdapter,
    config: HttpServerConfig,
    rate_state: Arc<Mutex<std::collections::HashMap<IpAddr, (Instant, u32)>>>,
}

impl MemOsHttpServer {
    pub async fn bind(address: SocketAddr, adapter: MemOsHttpAdapter) -> io::Result<Self> {
        let config = HttpServerConfig::from_environment()
            .map_err(|reason| io::Error::new(io::ErrorKind::InvalidInput, reason))?;
        Self::bind_with_config(address, adapter, config).await
    }

    pub async fn bind_with_config(
        address: SocketAddr,
        adapter: MemOsHttpAdapter,
        config: HttpServerConfig,
    ) -> io::Result<Self> {
        config
            .validate()
            .map_err(|s| io::Error::new(io::ErrorKind::InvalidInput, s))?;
        if !address.ip().is_loopback()
            && config
                .bearer_token
                .as_ref()
                .is_none_or(|token| token.trim().is_empty())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A non-loopback HTTP listener requires a Bearer token",
            ));
        }
        Ok(Self {
            listener: TcpListener::bind(address).await?,
            adapter,
            config,
            rate_state: Arc::new(Mutex::new(std::collections::HashMap::new())),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn run(self) -> io::Result<()> {
        // Keep the owned handle in this future. Drop requests Stop and joins the
        // worker, including listener failure and cancellation of the server task.
        let _scheduler = self
            .adapter
            .start_scheduler_worker(self.config.principal.as_ref())
            .map_err(|error| io::Error::other(error.to_string()))?;
        let permits = Arc::new(tokio::sync::Semaphore::new(128));
        // JoinSet aborts maintenance when this server future is dropped/aborted.
        let mut maintenance = tokio::task::JoinSet::new();
        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(30));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let (mut stream, peer) = tokio::select! {
                accepted = self.listener.accept() => accepted?,
                _ = ticks.tick() => {
                    if maintenance.is_empty() {
                        let adapter = self.adapter.clone();
                        let principal = self.config.principal.clone();
                        maintenance.spawn(async move {
                            if let Err(error) = adapter.recover_skill_publications(principal.as_ref()).await {
                                tracing::warn!(%error,"Skill publication background recovery deferred");
                            }
                            if let Err(error) = adapter.recover_dream_runs(principal.as_ref()).await {
                                tracing::warn!(%error,"Dream expired-run recovery deferred");
                            }
                            if let Err(error) = adapter.maintain_dream_hooks(principal.as_ref()).await {
                                tracing::warn!(%error,"Dream hook background maintenance deferred");
                            }
                        });
                    }
                    continue;
                }
                result = maintenance.join_next(), if !maintenance.is_empty() => {
                    if let Some(Err(error)) = result {
                        tracing::warn!(%error,"Dream hook maintenance task ended unexpectedly");
                    }
                    continue;
                }
            };
            let Ok(permit) = permits.clone().try_acquire_owned() else {
                let _ = write_json(
                    &mut stream,
                    503,
                    serde_json::json!({"code":503,"message":"server is busy","data":null}),
                )
                .await;
                continue;
            };
            let adapter = self.adapter.clone();
            let config = self.config.clone();
            let rate_state = self.rate_state.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if let Err(error) =
                    serve_connection(stream, peer, adapter, config, rate_state).await
                {
                    tracing::debug!(%error, "MemOS HTTP connection ended with error");
                }
            });
        }
    }
}

async fn serve_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    adapter: MemOsHttpAdapter,
    config: HttpServerConfig,
    rate_state: Arc<Mutex<std::collections::HashMap<IpAddr, (Instant, u32)>>>,
) -> io::Result<()> {
    let mut buffer = Vec::with_capacity(4096);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let header_end = loop {
        if buffer.len() > 32768 {
            return write_json(
                &mut stream,
                431,
                serde_json::json!({"error":"request headers too large"}),
            )
            .await;
        }
        let mut chunk = [0_u8; 4096];
        let read = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
            .await
            .map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "request read deadline exceeded")
            })??;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let header_text = std::str::from_utf8(&buffer[..header_end])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "request headers are not UTF-8"))?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parse_method(parts.next().unwrap_or_default())?;
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = std::collections::HashMap::<String, String>::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return write_json(
                &mut stream,
                400,
                serde_json::json!({"error":"invalid HTTP header"}),
            )
            .await;
        };
        let name = name.trim().to_ascii_lowercase();
        if headers.contains_key(&name)
            && matches!(
                name.as_str(),
                "content-length" | "authorization" | "transfer-encoding" | "origin" | "host"
            )
        {
            return write_json(
                &mut stream,
                400,
                serde_json::json!({"error":"duplicate framing or authorization header"}),
            )
            .await;
        }
        headers.insert(name, value.trim().to_owned());
    }
    if headers.contains_key("transfer-encoding") {
        return write_json(&mut stream,501,serde_json::json!({"code":501,"message":"transfer encoding is not supported","data":null})).await;
    }
    // This is a native-client API. Reject browser origins, including opaque
    // origins, before routing so cross-site form posts cannot mutate local data.
    if headers.contains_key("origin")
        || headers
            .get("sec-fetch-site")
            .is_some_and(|site| site != "none")
    {
        return write_json(
            &mut stream,
            403,
            serde_json::json!({"error":"browser-origin requests are not allowed"}),
        )
        .await;
    }
    if let Some(expected) = config.bearer_token.as_deref() {
        let supplied = headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "));
        if !bearer_matches(supplied, expected) {
            return write_json(
                &mut stream,
                401,
                serde_json::json!({"error":"unauthorized"}),
            )
            .await;
        }
    }
    if let Some(limit) = config.requests_per_minute {
        let mut state = rate_state.lock().await;
        let now = Instant::now();
        state.retain(|_, (start, _)| now.duration_since(*start).as_secs() < 60);
        // A TCP source port changes on each connection; it is not a quota identity.
        // Forwarded headers are deliberately not trusted without a proxy policy.
        let entry = state.entry(peer.ip()).or_insert((now, 0));
        if now.duration_since(entry.0).as_secs() >= 60 {
            *entry = (now, 0);
        }
        if entry.1 >= limit {
            return write_json(
                &mut stream,
                429,
                serde_json::json!({"error":"rate limit exceeded"}),
            )
            .await;
        }
        entry.1 += 1;
    }
    let content_length = match headers
        .get("content-length")
        .map(|value| value.parse::<usize>())
        .transpose()
    {
        Ok(length) => length.unwrap_or(0),
        Err(_) => {
            return write_json(
                &mut stream,
                400,
                serde_json::json!({"error":"invalid Content-Length"}),
            )
            .await;
        }
    };
    if content_length > 1_048_576 {
        return write_json(
            &mut stream,
            413,
            serde_json::json!({"error":"request too large"}),
        )
        .await;
    }
    while buffer.len() < header_end + content_length {
        let mut chunk = [0_u8; 4096];
        let read = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
            .await
            .map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "request read deadline exceeded")
            })??;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated request body",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body: Option<serde_json::Value> = if content_length == 0 {
        None
    } else {
        match serde_json::from_slice(&buffer[header_end..header_end + content_length]) {
            Ok(value) => Some(value),
            Err(_) => {
                let response = crate::http_memory_api::error_response(
                    crate::memory_api::MemoryApiError::Validation(
                        "invalid JSON request body".into(),
                    ),
                );
                return write_json(&mut stream, response.status, response.body).await;
            }
        }
    };
    if crate::http_skill_download::is_route(&path) {
        match crate::http_skill_download::handle(
            &adapter,
            &HttpRequest { method, path, body },
            config.principal.as_ref(),
        )
        .await
        {
            Ok(bytes) => {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                stream.write_all(header.as_bytes()).await?;
                stream.write_all(&bytes).await?;
                return stream.shutdown().await;
            }
            Err(response) => return write_json(&mut stream, response.status, response.body).await,
        }
    }
    if MemOsHttpAdapter::is_id_lookup(method, &path)
        || crate::http_scheduler::is_route(&path)
        || crate::http_scheduler::is_stream_route(&path)
        || crate::http_dream::is_route(&path)
    {
        let scope = config
            .principal
            .as_ref()
            .map(|principal| {
                principal
                    .cube_ids
                    .iter()
                    .map(|cube| crate::memory_api::MemoryIdentity {
                        workspace_id: principal.workspace_id.clone(),
                        cube_id: cube.clone(),
                        user_id: principal.user_id.clone(),
                        agent_id: principal.agent_id.clone(),
                        session_id: None,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if crate::http_scheduler::is_stream_route(&path) {
            if method != HttpMethod::Get {
                return write_json(
                    &mut stream,
                    405,
                    serde_json::json!({"code":405,"message":"method not allowed","data":null}),
                )
                .await;
            }
            return serve_scheduler_stream(
                &mut stream,
                adapter,
                HttpRequest { method, path, body },
                scope,
            )
            .await;
        }
        let response = adapter
            .handle_with_scope(HttpRequest { method, path, body }, &scope)
            .await;
        return write_json(&mut stream, response.status, response.body).await;
    }
    if let Some(principal) = &config.principal {
        if let Some(body) = body.as_ref() {
            let mut canonical = body.clone();
            if let Err(error) = crate::http_memory_api::normalize_compat_body(&mut canonical) {
                let response = crate::http_memory_api::error_response(error);
                return write_json(&mut stream, response.status, response.body).await;
            }
            let identity = canonical
                .get("identity")
                .cloned()
                .and_then(|v| serde_json::from_value::<crate::memory_api::MemoryIdentity>(v).ok());
            let permitted = identity.as_ref().is_some_and(|i| {
                i.workspace_id == principal.workspace_id
                    && i.user_id == principal.user_id
                    && i.agent_id == principal.agent_id
                    && principal.cube_ids.contains(&i.cube_id)
            });
            if !permitted {
                return write_json(&mut stream,403,serde_json::json!({"code":403,"message":"identity is outside the authenticated scope","data":null,"error":"forbidden"})).await;
            }
        }
    }
    if method == HttpMethod::Post
        && matches!(path.as_str(), "/product/chat/stream" | "/chat/stream")
    {
        return serve_chat_stream(&mut stream, adapter, body).await;
    }
    let response = adapter.handle(HttpRequest { method, path, body }).await;
    write_json(&mut stream, response.status, response.body).await
}

async fn serve_scheduler_stream(
    stream: &mut TcpStream,
    adapter: MemOsHttpAdapter,
    request: HttpRequest,
    scope: Vec<crate::memory_api::MemoryIdentity>,
) -> io::Result<()> {
    let (mut polling, mut event) = match adapter.prepare_scheduler_stream(request, &scope).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let response = crate::http_memory_api::error_response(error);
            return write_json(stream, response.status, response.body).await;
        }
    };
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n").await?;
    loop {
        let finished = matches!(event["status"].as_str(), Some("idle" | "timeout" | "error"));
        let bytes = format!("data: {event}\n\n");
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            stream.write_all(bytes.as_bytes()),
        )
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "scheduler stream write deadline exceeded",
            )
        })??;
        if finished {
            return Ok(());
        }
        let mut disconnected = [0u8; 1];
        tokio::select! {
            _=tokio::time::sleep(polling.sleep_duration())=>{},
            result=stream.read(&mut disconnected)=>{
                match result {
                    Ok(0)=>return Ok(()),
                    Ok(_)=>return Err(io::Error::new(io::ErrorKind::InvalidData,"unexpected bytes after SSE request")),
                    Err(error)=>return Err(error),
                }
            }
        }
        event = match adapter.poll_scheduler_stream(&mut polling).await {
            Ok(event) => event,
            Err(error) => polling.error(error),
        };
    }
}

async fn serve_chat_stream(
    stream: &mut TcpStream,
    adapter: MemOsHttpAdapter,
    body: Option<serde_json::Value>,
) -> io::Result<()> {
    let prepared = match adapter.prepare_stream(body).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let response = crate::http_memory_api::error_response(error);
            return write_json(stream, response.status, response.body).await;
        }
    };
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n").await?;
    enum Item {
        Text(String),
        Finished(Result<String, String>),
    }
    let (sender, mut receiver) = tokio::sync::mpsc::channel(8);
    let model = prepared.model.clone();
    let messages = prepared.messages.clone();
    let options = prepared.options.clone();
    let mut prepared = Some(prepared);
    let worker = tokio::task::spawn_blocking(move || {
        let mut text = String::new();
        let result = model
            .generate_stream_for_operation("memory_answer", &messages, &options, &mut |delta| {
                if sender.blocking_send(Item::Text(delta.into())).is_err() {
                    return false;
                }
                text.push_str(delta);
                true
            })
            .map(|()| text);
        let _ = sender.blocking_send(Item::Finished(result));
    });
    while let Some(item) = receiver.recv().await {
        let event = match item {
            Item::Text(text) => {
                let check = match prepared.as_ref() {
                    Some(prepared) => adapter.revalidate_stream(prepared).await,
                    None => Err(crate::memory_api::MemoryApiError::ServiceUnavailable(
                        "chat already finished".into(),
                    )),
                };
                match check {
                    Ok(()) => serde_json::json!({"type":"text","data":text}),
                    Err(error) => serde_json::json!({"type":"error","data":error.to_string()}),
                }
            }
            Item::Finished(Ok(text)) => {
                // No writeback until the provider reports successful completion.
                match adapter
                    .finish_stream(
                        prepared
                            .take()
                            .ok_or_else(|| io::Error::other("chat already finished"))?,
                        text,
                    )
                    .await
                {
                    Ok(response) => serde_json::json!({"type":"done","data":response}),
                    Err(error) => serde_json::json!({"type":"error","data":error.to_string()}),
                }
            }
            Item::Finished(Err(error)) => serde_json::json!({"type":"error","data":error}),
        };
        let finished = event["type"] == "done" || event["type"] == "error";
        let bytes = format!("data: {}\n\n", event);
        stream.write_all(bytes.as_bytes()).await?;
        if finished {
            // Unblock a provider already waiting on a queued chunk after revocation.
            receiver.close();
            worker.await.map_err(|e| io::Error::other(e.to_string()))?;
            return Ok(());
        }
    }
    worker.await.map_err(|e| io::Error::other(e.to_string()))?;
    stream
        .write_all(b"data: {\"type\":\"error\",\"data\":\"provider ended without completion\"}\n\n")
        .await
}

fn parse_method(value: &str) -> io::Result<HttpMethod> {
    match value {
        "GET" => Ok(HttpMethod::Get),
        "POST" => Ok(HttpMethod::Post),
        "PUT" => Ok(HttpMethod::Put),
        "DELETE" => Ok(HttpMethod::Delete),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported HTTP method",
        )),
    }
}

async fn write_json(
    stream: &mut TcpStream,
    status: u16,
    body: serde_json::Value,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        422 => "Unprocessable Entity",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&bytes).await
}

/// 比较客户端提交的 Bearer token 与期望值，耗时与内容无关。
///
/// 普通的 `==` 在第一个不同字节处就返回，响应时间会泄露"前缀对了多少"。这里先对两边各做一次
/// SHA-256，再比较定长摘要，并且比较本身不提前退出，所以无论 token 多长、错在哪一位，耗时都一样。
/// 没有提交 token（`None`）一律不匹配。
fn bearer_matches(supplied: Option<&str>, expected: &str) -> bool {
    use sha2::{Digest, Sha256};
    let Some(supplied) = supplied else {
        return false;
    };
    let supplied_digest = Sha256::digest(supplied.as_bytes());
    let expected_digest = Sha256::digest(expected.as_bytes());
    let mut difference = 0u8;
    for (left, right) in supplied_digest.iter().zip(expected_digest.iter()) {
        difference |= left ^ right;
    }
    difference == 0
}

#[cfg(test)]
mod bearer_comparison_tests {
    use super::bearer_matches;

    #[test]
    fn accepts_only_the_exact_token() {
        assert!(bearer_matches(Some("s3cret-token"), "s3cret-token"));
        assert!(
            !bearer_matches(Some("s3cret-tokeN"), "s3cret-token"),
            "last byte differs"
        );
        assert!(
            !bearer_matches(Some("S3cret-token"), "s3cret-token"),
            "first byte differs"
        );
        assert!(
            !bearer_matches(Some("s3cret-token "), "s3cret-token"),
            "trailing space is not ignored"
        );
        assert!(
            !bearer_matches(Some("s3cret"), "s3cret-token"),
            "a prefix is not a match"
        );
        assert!(
            !bearer_matches(Some("s3cret-token-and-more"), "s3cret-token"),
            "an extension is not a match"
        );
    }

    #[test]
    fn missing_or_empty_credentials_never_match() {
        assert!(!bearer_matches(None, "s3cret-token"));
        assert!(!bearer_matches(Some(""), "s3cret-token"));
        // 期望值为空时（配置错误）也不能让空 token 通过：服务启动时本来就拒绝空 token，
        // 这里再确认比较函数自身不会把 "" 当成匹配任意输入。
        assert!(!bearer_matches(Some("anything"), ""));
        assert!(
            bearer_matches(Some(""), ""),
            "equal empty strings are equal; the startup check is what forbids an empty token"
        );
    }

    #[test]
    fn handles_unicode_and_long_inputs_without_panicking() {
        let long = "x".repeat(100_000);
        assert!(bearer_matches(Some(&long), &long));
        assert!(!bearer_matches(Some(&long), &format!("{long}y")));
        assert!(bearer_matches(Some("令牌-🔑"), "令牌-🔑"));
        assert!(!bearer_matches(Some("令牌-🔑"), "令牌-🗝"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_memory_api::MemOsHttpAdapter;
    use crate::memory_api::MemoryApi;
    use tempfile::tempdir;

    #[tokio::test]
    async fn scheduler_disconnect_cancels_connection_task_during_long_poll_sleep() {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let directory = tempdir().unwrap();
        let context = crate::memos_generation::context_for_workspace(directory.path()).unwrap();
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap();
        let identity = crate::MemoryIdentity {
            workspace_id: poem_cli::memory::memory_workspace_id(directory.path()),
            cube_id: "cube".into(),
            user_id: Some("root".into()),
            agent_id: None,
            session_id: None,
        };
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        api.sqlite_store()
            .enqueue_scheduler_task(
                &identity.access(),
                &serde_json::json!({"user_id":"root",
            "mem_cube_id":"cube","item_id":"pending","label":"add","content":"work"}),
            )
            .await
            .unwrap();
        let adapter = MemOsHttpAdapter::new(api).with_cube_context(context);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let task = tokio::spawn(async move {
            serve_scheduler_stream(&mut server,adapter,HttpRequest::empty(HttpMethod::Get,
                "/product/scheduler/wait/stream?user_name=root&poll_interval=60&timeout_seconds=3600"),
                vec![identity]).await
        });
        let mut reader = BufReader::new(client);
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if let Some(data) = line.strip_prefix("data: ") {
                let event: serde_json::Value = serde_json::from_str(data.trim()).unwrap();
                assert_eq!(event["status"], "running");
                break;
            }
        }
        drop(reader);
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .expect("disconnect should cancel immediately rather than sleep 60 seconds")
            .unwrap()
            .unwrap();
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn transient_dream_commit_failure_schedules_retry_and_replays_retained_plan() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("transient-retry.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let identity = crate::MemoryIdentity {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            cube_id: "c".into(),
            agent_id: None,
            session_id: None,
        };
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let store = api.sqlite_store();
        store
            .claim_dream_run(&identity.access(), "u", "c", "interrupted-retry")
            .await
            .unwrap()
            .unwrap();
        let plan = poem_db::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: None,
        };
        store
            .stage_dream_plan(&identity.access(), "c", "interrupted-retry", &plan)
            .await
            .unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE memos_dream_leases SET lease_until=0")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER fail_dream_commit BEFORE INSERT ON memos_dream_receipts BEGIN SELECT RAISE(ABORT,'temporary commit failure'); END").execute(&pool).await.unwrap();
        let adapter = MemOsHttpAdapter::new(api.clone()).with_dream_enabled(true);
        assert_eq!(adapter.recover_dream_runs(None).await.unwrap(), 1);
        let failed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if let Some(task) = store
                    .current_dream_run(&identity.access(), "u", "c")
                    .await
                    .unwrap()
                {
                    let status = store
                        .task_status(
                            &identity.access(),
                            "u",
                            &task,
                            chrono::Utc::now().timestamp(),
                        )
                        .await
                        .unwrap();
                    if status
                        .as_ref()
                        .is_some_and(|s| s["status"] == "failed" && s["retry_count"] == 1)
                    {
                        break task;
                    }
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("runtime schedules transient database failure");
        assert_eq!(
            store
                .dream_plan(&identity.access(), "c", &failed)
                .await
                .unwrap(),
            Some(plan)
        );
        assert_eq!(adapter.recover_dream_runs(None).await.unwrap(), 0);
        sqlx::query("DROP TRIGGER fail_dream_commit")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE memos_dream_retries SET next_attempt_at=0")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(adapter.recover_dream_runs(None).await.unwrap(), 1);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while store
                .current_dream_run(&identity.access(), "u", "c")
                .await
                .unwrap()
                .is_some()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retry commits retained plan");
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_retries")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        let completed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_task_status WHERE json_extract(payload,'$.status')='completed'").fetch_one(&pool).await.unwrap();
        assert_eq!(completed, 1);
        pool.close().await;
    }

    #[tokio::test]
    async fn startup_recovers_expired_dream_plan_and_leaves_live_worker_untouched() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("run-recovery.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let identity = crate::MemoryIdentity {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            cube_id: "expired".into(),
            agent_id: None,
            session_id: Some("original-session".into()),
        };
        for cube in ["expired", "live"] {
            let identity = crate::MemoryIdentity {
                cube_id: cube.into(),
                ..identity.clone()
            };
            api.create_cube(crate::CreateCubeRequest {
                identity: identity.clone(),
                name: None,
                path: None,
            })
            .await
            .unwrap();
            api.sqlite_store()
                .claim_dream_run(&identity.access(), "u", cube, cube)
                .await
                .unwrap()
                .unwrap();
        }
        let plan = poem_db::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: None,
        };
        api.sqlite_store()
            .stage_dream_plan(&identity.access(), "expired", "expired", &plan)
            .await
            .unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE memos_dream_leases SET lease_until=0 WHERE cube_id='expired'")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        drop(api);
        let api = MemoryApi::open(&path).await.unwrap();
        let adapter = MemOsHttpAdapter::new(api.clone()).with_dream_enabled(true);
        let excluded = HttpPrincipal {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            agent_id: None,
            cube_ids: vec!["other".into()],
        };
        assert_eq!(
            adapter.recover_dream_runs(Some(&excluded)).await.unwrap(),
            0
        );
        let server = MemOsHttpServer::bind("127.0.0.1:0".parse().unwrap(), adapter)
            .await
            .unwrap();
        let task = tokio::spawn(server.run());
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while api
                .sqlite_store()
                .current_dream_run(&identity.access(), "u", "expired")
                .await
                .unwrap()
                .is_some()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("startup automatically commits recovered plan");
        let old = api
            .sqlite_store()
            .task_status(
                &identity.access(),
                "u",
                "expired",
                chrono::Utc::now().timestamp(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(old["status"], "cancelled");
        let new = old["superseded_by"].as_str().unwrap();
        assert_eq!(
            api.sqlite_store()
                .task_status(&identity.access(), "u", new, chrono::Utc::now().timestamp())
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
        assert_eq!(
            api.sqlite_store()
                .current_dream_run(&identity.access(), "u", "live")
                .await
                .unwrap()
                .as_deref(),
            Some("live")
        );
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn startup_recovers_only_authorized_stale_local_skill_publications() {
        use serde_json::json;
        let dir = tempdir().unwrap();
        let path = dir.path().join("skills.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let mut context =
            poem_cli::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        let root = dir.path().join("published");
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(), json!({"config":{"skills_dir_config":{"skills_local_tmp_dir":dir.path().join("tmp"),"skills_local_dir":root}}}));
        let workspace = poem_cli::memory::memory_workspace_id(dir.path());
        let mut archives = Vec::new();
        for cube in ["allowed", "excluded"] {
            let identity = crate::MemoryIdentity {
                workspace_id: workspace.clone(),
                user_id: Some("u".into()),
                cube_id: cube.into(),
                agent_id: None,
                session_id: None,
            };
            api.create_cube(crate::CreateCubeRequest {
                identity: identity.clone(),
                name: None,
                path: None,
            })
            .await
            .unwrap();
            let suffix = format!(
                "{}/{}/{}",
                poem_cli::memos_skill_files::scope_component(&workspace).unwrap(),
                poem_cli::memos_skill_files::scope_component(cube).unwrap(),
                poem_cli::memos_skill_files::scope_component("u").unwrap()
            );
            let scoped = root.join(&suffix);
            std::fs::create_dir_all(&scoped).unwrap();
            let archive = scoped.canonicalize().unwrap().join("orphan.zip");
            let store = api.sqlite_store();
            store.register_skill_publication(&identity.access(), cube, &format!("memory-{cube}"), cube, &json!({"zip_path":archive,"filename":"orphan.zip","download_path":format!("/download/{suffix}/orphan.zip"),"publish_protocol":"sqlite-fenced-v1"})).await.unwrap();
            store
                .publish_skill_publication(&identity.access(), cube, cube, || {
                    std::fs::write(&archive, b"orphan").map_err(poem_db::DatabaseError::Io)
                })
                .await
                .unwrap();
            archives.push((identity, archive));
        }
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE memos_skill_publications SET updated_at=0")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        let principal = HttpPrincipal {
            workspace_id: workspace,
            user_id: Some("u".into()),
            agent_id: None,
            cube_ids: vec!["allowed".into()],
        };
        let adapter = MemOsHttpAdapter::new(api.clone()).with_cube_context(context);
        let mut excluded = principal.clone();
        excluded.cube_ids = vec!["other".into()];
        assert_eq!(
            adapter
                .recover_skill_publications(Some(&excluded))
                .await
                .unwrap(),
            0
        );
        assert!(archives.iter().all(|(_, path)| path.exists()));
        let server = MemOsHttpServer::bind_with_config(
            "127.0.0.1:0".parse().unwrap(),
            adapter,
            HttpServerConfig {
                bearer_token: Some("secret".into()),
                principal: Some(principal),
                requests_per_minute: None,
            },
        )
        .await
        .unwrap();
        let task = tokio::spawn(server.run());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let pending = api
                    .sqlite_store()
                    .stale_skill_publications(&archives[0].0.access(), "allowed", i64::MAX)
                    .await
                    .unwrap();
                if pending.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("startup recovers stale publication without incoming traffic");
        assert!(!archives[0].1.exists());
        assert!(archives[1].1.exists());
        assert_eq!(
            api.sqlite_store()
                .stale_skill_publications(&archives[1].0.access(), "excluded", i64::MAX)
                .await
                .unwrap()
                .len(),
            1
        );
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn startup_retries_committed_hooks_without_an_http_request_and_respects_principal() {
        struct Hook(Arc<tokio::sync::Notify>);
        impl crate::DreamPersistenceHook for Hook {
            fn after_persist_delivery(
                &self,
                cube: &str,
                task: &str,
                results: &mut Vec<serde_json::Value>,
            ) -> Result<(), String> {
                assert_eq!(cube, "cube");
                assert_eq!(task, "pending-hook");
                assert_eq!(results[0]["persisted"], true);
                self.0.notify_one();
                Ok(())
            }
        }
        let dir = tempdir().unwrap();
        let path = dir.path().join("maintenance.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let identity = crate::MemoryIdentity {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            cube_id: "cube".into(),
            agent_id: None,
            session_id: None,
        };
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let store = api.sqlite_store();
        store
            .claim_dream_run(&identity.access(), "u", "cube", "pending-hook")
            .await
            .unwrap()
            .unwrap();
        let plan = poem_db::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: Some(vec![serde_json::json!({"persisted":true})]),
        };
        store
            .stage_dream_plan(&identity.access(), "cube", "pending-hook", &plan)
            .await
            .unwrap();
        store
            .commit_dream_outputs(&identity.access(), "cube", vec![], &[], "pending-hook", 0)
            .await
            .unwrap();
        drop(api);
        let api = MemoryApi::open(&path).await.unwrap();
        let delivered = Arc::new(tokio::sync::Notify::new());
        let adapter = MemOsHttpAdapter::new(api.clone())
            .with_dream_persistence_hook(Arc::new(Hook(delivered.clone())));
        let mut principal = HttpPrincipal {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            agent_id: None,
            cube_ids: vec!["excluded".into()],
        };
        assert_eq!(
            adapter
                .maintain_dream_hooks(Some(&principal))
                .await
                .unwrap(),
            0
        );
        principal.cube_ids = vec!["cube".into()];
        let server = MemOsHttpServer::bind_with_config(
            "127.0.0.1:0".parse().unwrap(),
            adapter,
            HttpServerConfig {
                bearer_token: Some("secret".into()),
                principal: Some(principal),
                requests_per_minute: None,
            },
        )
        .await
        .unwrap();
        let task = tokio::spawn(server.run());
        tokio::time::timeout(std::time::Duration::from_secs(3), delivered.notified())
            .await
            .expect("startup drains pending hooks without incoming traffic");
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let scopes = api
                    .sqlite_store()
                    .pending_dream_hook_scopes(
                        &poem_db::MemoryAccessContext::system(),
                        None,
                        chrono::Utc::now().timestamp() + 301,
                    )
                    .await
                    .unwrap();
                if scopes.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("successful delivery is acknowledged");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn serves_health_over_real_tcp() {
        let directory = tempdir().unwrap();
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap();
        let server =
            MemOsHttpServer::bind("127.0.0.1:0".parse().unwrap(), MemOsHttpAdapter::new(api))
                .await
                .unwrap();
        let address = server.local_addr().unwrap();
        let task = tokio::spawn(server.run());
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200 OK"));
        task.abort();
    }

    #[tokio::test]
    async fn configured_bearer_token_is_enforced_before_routing() {
        let directory = tempdir().unwrap();
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap();
        let server = MemOsHttpServer::bind_with_config(
            "127.0.0.1:0".parse().unwrap(),
            MemOsHttpAdapter::new(api),
            HttpServerConfig {
                bearer_token: Some("secret".into()),
                requests_per_minute: None,
                principal: None,
            },
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let task = tokio::spawn(server.run());
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 401 Unauthorized"));
        task.abort();
    }
}
