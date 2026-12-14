//! Resolve once, validate every address, and pass those addresses to the socket layer.
use crate::McpError;
use poem_sandbox::NetworkGuard;
use std::{io, net::SocketAddr, sync::Arc, time::Duration};

fn check_addresses(guard: Option<&NetworkGuard>, addresses: &[SocketAddr]) -> io::Result<()> {
    if addresses.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "MCP host has no addresses",
        ));
    }
    if let Some(guard) = guard {
        for address in addresses {
            guard.check_resolved_ip(address.ip()).map_err(|error| {
                io::Error::new(io::ErrorKind::PermissionDenied, error.to_string())
            })?;
        }
    }
    Ok(())
}

struct CheckedResolver(NetworkGuard);

impl reqwest::dns::Resolve for CheckedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guard = self.0.clone();
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .collect::<Vec<_>>();
            check_addresses(Some(&guard), &addresses)?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub(crate) fn checked_http_builder(
    builder: reqwest::ClientBuilder,
    guard: Option<&NetworkGuard>,
) -> reqwest::ClientBuilder {
    let builder = builder.redirect(reqwest::redirect::Policy::none());
    match guard {
        // An inherited proxy may resolve the destination remotely and bypass
        // our resolver. A guarded transport must connect directly.
        Some(guard) => builder
            .no_proxy()
            .dns_resolver(Arc::new(CheckedResolver(guard.clone()))),
        None => builder,
    }
}

type WebSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// 与 transport.rs 中 MAX_HTTP_RESPONSE_BODY_BYTES 保持一致的 WebSocket 单消息上限。
const MAX_WEBSOCKET_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// 单个 WebSocket 帧 payload 上限（不超过消息上限）。
const MAX_WEBSOCKET_FRAME_BYTES: usize = 8 * 1024 * 1024;

fn websocket_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    let mut config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    config.max_message_size = Some(MAX_WEBSOCKET_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_WEBSOCKET_FRAME_BYTES);
    config
}

pub(crate) async fn connect_websocket(
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
    guard: Option<&NetworkGuard>,
    timeout: Duration,
) -> Result<WebSocket, McpError> {
    let connect = async {
        let uri = request.uri();
        let host = uri.host().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "MCP WebSocket has no host")
        })?;
        let host = host.trim_matches(['[', ']']);
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("wss") {
                443
            } else {
                80
            });
        let addresses = tokio::net::lookup_host((host, port))
            .await?
            .collect::<Vec<_>>();
        check_addresses(guard, &addresses)?;
        let stream = tokio::net::TcpStream::connect(addresses.as_slice()).await?;
        // Preserve the original request hostname for Host and TLS SNI, without
        // performing another DNS lookup inside tungstenite.
        tokio_tungstenite::client_async_tls_with_config(
            request,
            stream,
            Some(websocket_config()),
            None,
        )
        .await
        .map(|(stream, _)| stream)
        .map_err(io::Error::other)
    };
    tokio::time::timeout(timeout, connect)
        .await
        .map_err(|_| McpError::TimedOut)?
        .map_err(|error| McpError::Io {
            context: "MCP WebSocket connection".into(),
            description: error.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_sandbox::NetworkPermission;

    #[tokio::test]
    async fn http_client_returns_redirect_without_following_it() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let bytes_read = stream.read(&mut request).await.unwrap();
            assert!(bytes_read > 0, "client closed before sending its request");
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        });
        let client = checked_http_builder(reqwest::Client::builder().no_proxy(), None)
            .build()
            .unwrap();
        let response = client
            .get(format!("http://{address}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn guarded_client_rejects_private_dns_results() {
        let guard = NetworkGuard::new(NetworkPermission::AllowAll);
        let client = checked_http_builder(reqwest::Client::builder(), Some(&guard))
            .build()
            .unwrap();
        let error = client.get("http://localhost:1/").send().await.unwrap_err();
        let mut cause: &dyn std::error::Error = &error;
        let mut denied = false;
        while let Some(source) = cause.source() {
            denied |=
                source.to_string().contains("127.0.0.1") || source.to_string().contains("::1");
            cause = source;
        }
        assert!(denied, "{error:?}");
    }

    #[test]
    fn mixed_dns_answers_are_rejected_before_any_connection() {
        let guard = NetworkGuard::new(NetworkPermission::AllowAll);
        let public = "8.8.8.8:443".parse().unwrap();
        assert!(check_addresses(Some(&guard), &[public]).is_ok());
        for private in ["127.0.0.1:443", "10.0.0.1:443", "[::ffff:127.0.0.1]:443"] {
            assert_eq!(
                check_addresses(Some(&guard), &[public, private.parse().unwrap()])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        assert!(check_addresses(Some(&guard), &[]).is_err());
    }
}
