//! SendMessage 跨会话传输实现。
//!
//! 该模块提供 `BridgeCrossSessionTransport` 和 `UdsCrossSessionTransport`，
//! 实现跨会话文本消息发送。
//!
//! 设计原则：
//! - Fail-closed：bridge/socket 不可用时返回错误
//! - 与 poem-tools 的 trait 解耦：poem-remote 不依赖 poem-tools，
//!   由应用层（poem-cli）做 trait 适配
//! - Bridge transport 使用 Bridge API 的 session events 端点

use std::sync::Arc;

use crate::bridge_api::BridgeApiClient;
use poem_i18n::t_with_params;

/// 跨会话消息发送请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossSessionSendRequest {
    /// 完整 `to` 地址（如 `bridge:session-123`）。
    pub to: String,
    /// 去掉 scheme 后的目标标识（如 `session-123`）。
    pub target: String,
    /// 发送的文本消息。
    pub message: String,
    /// 可选摘要。
    pub summary: Option<String>,
}

/// 跨会话消息发送结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrossSessionSendStatus {
    /// 消息已成功发送。
    Delivered,
    /// Transport accepted the event; recipient delivery is not confirmed.
    Accepted,
    /// Peer explicitly held the message without delivery.
    Held { reason: Option<String> },
    /// The write occurred, but its delivery result is unknown.
    Unconfirmed { reason: String },
    /// 发送失败。
    Failed { error: Option<String> },
    /// bridge 在发送前已断开连接。
    DisconnectedBeforeSend,
}

/// 通过 Remote Control Bridge 发送跨会话消息的 transport。
///
/// 使用 `BridgeApiClient` 的 `send_session_event` 方法
/// 将文本消息作为事件发送到目标会话。
pub struct BridgeCrossSessionTransport {
    client: Arc<std::sync::Mutex<BridgeApiClient>>,
}

impl std::fmt::Debug for BridgeCrossSessionTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeCrossSessionTransport")
            .field("client", &"<BridgeApiClient>")
            .finish()
    }
}

impl Clone for BridgeCrossSessionTransport {
    fn clone(&self) -> Self {
        Self {
            client: Arc::clone(&self.client),
        }
    }
}

impl BridgeCrossSessionTransport {
    /// 创建新的 bridge 跨会话 transport。
    pub fn new(client: Arc<std::sync::Mutex<BridgeApiClient>>) -> Self {
        Self { client }
    }

    /// 发送跨会话文本消息。
    ///
    /// 使用 Bridge API 的 session events 端点 POST 消息。
    /// 需要 bridge 已连接且目标会话可路由。
    pub fn send_text(
        &self,
        request: &CrossSessionSendRequest,
    ) -> Result<CrossSessionSendStatus, String> {
        self.send_text_inner(request, None)
    }

    /// Send with an optional stable idempotency/correlation key. Older peers
    /// may ignore the additive payload field; their status semantics are unchanged.
    pub fn send_text_with_message_id(
        &self,
        request: &CrossSessionSendRequest,
        message_id: &str,
    ) -> Result<CrossSessionSendStatus, String> {
        validate_message_id(message_id)?;
        self.send_text_inner(request, Some(message_id))
    }

    fn send_text_inner(
        &self,
        request: &CrossSessionSendRequest,
        message_id: Option<&str>,
    ) -> Result<CrossSessionSendStatus, String> {
        let target_session_id = &request.target;
        if target_session_id.is_empty() {
            return Err(t_with_params(
                "remote.bridgeTargetSessionIdCannotBeEmpty",
                &[],
            ));
        }

        let mut client = self
            .client
            .lock()
            .map_err(|e| format!("bridge client lock failed: {e}"))?;

        // 检查 bridge 是否已注册
        if client.registered_environment_id().is_none() {
            return Ok(CrossSessionSendStatus::DisconnectedBeforeSend);
        }

        // 通过 send_session_event 发送跨会话消息
        let payload = bridge_send_message_payload(request, message_id);

        match client.send_session_event(target_session_id, "send_message", &payload) {
            crate::bridge_api::BridgeApiResult::Ok(()) => Ok(CrossSessionSendStatus::Accepted),
            crate::bridge_api::BridgeApiResult::Fatal(error) => {
                Err(format!("bridge send_message failed: {error}"))
            }
            crate::bridge_api::BridgeApiResult::Retryable(error) => {
                Ok(CrossSessionSendStatus::Unconfirmed {
                    reason: format!("bridge send_message was not confirmed: {error}"),
                })
            }
        }
    }
}

/// UDS 跨会话 transport（Unix Domain Socket）。
///
/// 通过 Unix Domain Socket 将消息发送到本地其他 poem 进程。
#[derive(Debug, Clone)]
pub struct UdsCrossSessionTransport {
    socket_path: String,
}

impl UdsCrossSessionTransport {
    /// 创建新的 UDS transport。
    pub fn new(socket_path: String) -> Self {
        Self { socket_path }
    }

    /// 发送跨会话文本消息（Unix Domain Socket）。
    pub fn send_text(
        &self,
        request: &CrossSessionSendRequest,
    ) -> Result<CrossSessionSendStatus, String> {
        self.send_text_inner(request, None)
    }

    /// Send with an optional stable idempotency/correlation key.
    pub fn send_text_with_message_id(
        &self,
        request: &CrossSessionSendRequest,
        message_id: &str,
    ) -> Result<CrossSessionSendStatus, String> {
        validate_message_id(message_id)?;
        self.send_text_inner(request, Some(message_id))
    }

    fn send_text_inner(
        &self,
        request: &CrossSessionSendRequest,
        message_id: Option<&str>,
    ) -> Result<CrossSessionSendStatus, String> {
        #[cfg(not(unix))]
        {
            let _ = (request, message_id);
            return Err(t_with_params(
                "remote.udsTransportUnavailable",
                &[("path", &self.socket_path)],
            ));
        }

        #[cfg(unix)]
        {
            use std::io::{Read, Write};
            use std::os::unix::net::UnixStream;

            let payload = uds_send_message_payload(request, message_id);

            let mut stream = UnixStream::connect(&self.socket_path)
                .map_err(|e| format!("UDS connect failed ({}): {e}", self.socket_path))?;

            let body = payload.to_string();
            if let Err(error) = stream.write_all(body.as_bytes()) {
                return Ok(CrossSessionSendStatus::Unconfirmed {
                    reason: format!("UDS message write did not complete: {error}"),
                });
            }
            if let Err(error) = stream.flush() {
                return Ok(CrossSessionSendStatus::Unconfirmed {
                    reason: format!("UDS message flush did not complete: {error}"),
                });
            }

            // 读取简单确认（1秒超时）。UnixStream::read 不保证一次返回完整
            // JSON；继续补读 EOF/JSON 完整体，同时限制 peer 可发送的确认大小。
            match stream.set_read_timeout(Some(std::time::Duration::from_secs(1))) {
                Ok(()) => Ok(read_peer_acknowledgement(&mut stream)),
                Err(error) => Ok(CrossSessionSendStatus::Unconfirmed {
                    reason: format!(
                        "Peer acknowledgement timeout could not be configured: {error}"
                    ),
                }),
            }
        }
    }
}

fn validate_message_id(message_id: &str) -> Result<(), String> {
    if message_id.is_empty()
        || message_id.len() > 128
        || !message_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
    {
        return Err(
            "cross-session message_id must be 1..128 ASCII letters, digits, '-', '_' or ':'".into(),
        );
    }
    Ok(())
}

fn bridge_send_message_payload(
    request: &CrossSessionSendRequest,
    message_id: Option<&str>,
) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "type": "send_message",
        "from": request.to,
        "text": request.message,
        "summary": request.summary,
    });
    if let Some(message_id) = message_id {
        payload["message_id"] = serde_json::Value::String(message_id.to_string());
    }
    payload
}

#[cfg(any(unix, test))]
fn uds_send_message_payload(
    request: &CrossSessionSendRequest,
    message_id: Option<&str>,
) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "type": "send_message",
        "to": request.to,
        "target": request.target,
        "text": request.message,
        "summary": request.summary,
    });
    if let Some(message_id) = message_id {
        payload["message_id"] = serde_json::Value::String(message_id.to_string());
    }
    payload
}

#[cfg(any(unix, test))]
fn read_peer_acknowledgement(reader: &mut impl std::io::Read) -> CrossSessionSendStatus {
    const MAX_ACK_BYTES: usize = 4096;
    let mut bytes = Vec::with_capacity(256);
    let mut chunk = [0u8; 256];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) if bytes.is_empty() => {
                return CrossSessionSendStatus::Unconfirmed {
                    reason: "Peer closed without an acknowledgement".into(),
                };
            }
            Ok(0) => return parse_peer_acknowledgement(&bytes),
            Ok(count) => {
                if bytes.len().saturating_add(count) > MAX_ACK_BYTES {
                    return CrossSessionSendStatus::Unconfirmed {
                        reason: "Peer acknowledgement exceeded the 4096-byte limit".into(),
                    };
                }
                bytes.extend_from_slice(&chunk[..count]);
                match serde_json::from_slice::<serde_json::Value>(&bytes) {
                    Ok(_) => return parse_peer_acknowledgement(&bytes),
                    Err(error) if error.is_eof() => continue,
                    Err(_) => {
                        return CrossSessionSendStatus::Unconfirmed {
                            reason: "Peer acknowledgement was not valid JSON".into(),
                        };
                    }
                }
            }
            Err(error) => {
                return CrossSessionSendStatus::Unconfirmed {
                    reason: format!("Peer acknowledgement was not received: {error}"),
                };
            }
        }
    }
}

#[cfg(any(unix, test))]
fn parse_peer_acknowledgement(bytes: &[u8]) -> CrossSessionSendStatus {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return CrossSessionSendStatus::Unconfirmed {
            reason: "Peer acknowledgement was not valid JSON".into(),
        };
    };
    match value["status"].as_str() {
        // `ok` only confirms that the peer accepted the request. The repository
        // has no UDS receiver contract proving it means recipient delivery, so
        // reserve Delivered for an explicit peer status.
        Some("delivered") => CrossSessionSendStatus::Delivered,
        Some("ok" | "accepted" | "queued") => CrossSessionSendStatus::Accepted,
        Some("held") => CrossSessionSendStatus::Held {
            reason: value["reason"].as_str().map(str::to_string),
        },
        Some("failed" | "error") => CrossSessionSendStatus::Failed {
            error: value["error"].as_str().map(str::to_string),
        },
        _ => CrossSessionSendStatus::Unconfirmed {
            reason: "Peer acknowledgement contained no recognized delivery status".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ChunkedReader<'a> {
        bytes: &'a [u8],
        chunk_size: usize,
        offset: usize,
    }

    impl std::io::Read for ChunkedReader<'_> {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            if self.offset >= self.bytes.len() {
                return Ok(0);
            }
            let count = output
                .len()
                .min(self.chunk_size)
                .min(self.bytes.len() - self.offset);
            output[..count].copy_from_slice(&self.bytes[self.offset..self.offset + count]);
            self.offset += count;
            Ok(count)
        }
    }

    #[test]
    fn peer_acknowledgement_preserves_held_and_unknown_delivery() {
        assert_eq!(
            parse_peer_acknowledgement(br#"{"status":"ok"}"#),
            CrossSessionSendStatus::Accepted
        );
        assert_eq!(
            parse_peer_acknowledgement(br#"{"status":"delivered"}"#),
            CrossSessionSendStatus::Delivered
        );
        assert_eq!(
            parse_peer_acknowledgement(br#"{"status":"queued"}"#),
            CrossSessionSendStatus::Accepted
        );
        assert_eq!(
            parse_peer_acknowledgement(br#"{"status":"held","reason":"recipient review pending"}"#),
            CrossSessionSendStatus::Held {
                reason: Some("recipient review pending".into())
            }
        );
        for bytes in [b"".as_slice(), b"broken", b"{}", br#"{"status":"unknown"}"#] {
            assert!(matches!(
                parse_peer_acknowledgement(bytes),
                CrossSessionSendStatus::Unconfirmed { .. }
            ));
        }
    }

    #[test]
    fn invocation_aware_payload_adds_message_id_without_changing_legacy_shape() {
        let request = CrossSessionSendRequest {
            to: "bridge:session-a".into(),
            target: "session-a".into(),
            message: "hello".into(),
            summary: None,
        };
        let legacy = bridge_send_message_payload(&request, None);
        assert!(legacy.get("message_id").is_none());
        let identified = bridge_send_message_payload(&request, Some("cross-session:abc123"));
        assert_eq!(identified["message_id"], "cross-session:abc123");
        assert_eq!(identified["text"], legacy["text"]);

        let uds = uds_send_message_payload(&request, Some("cross-session:abc123"));
        assert_eq!(uds["message_id"], "cross-session:abc123");
        assert_eq!(uds["target"], request.target);
        assert!(validate_message_id("cross-session:abc123").is_ok());
        assert!(validate_message_id("bad id").is_err());
        assert!(validate_message_id(&"x".repeat(129)).is_err());
    }

    #[test]
    fn uds_acknowledgement_reads_fragmented_json_without_truncating_reason() {
        let reason = "recipient is waiting for a long approval explanation ".repeat(8);
        let acknowledgement = format!(
            "{{\"status\":\"held\",\"reason\":{}}}",
            serde_json::to_string(&reason).unwrap()
        );
        let mut reader = ChunkedReader {
            bytes: acknowledgement.as_bytes(),
            chunk_size: 7,
            offset: 0,
        };
        assert_eq!(
            read_peer_acknowledgement(&mut reader),
            CrossSessionSendStatus::Held {
                reason: Some(reason)
            },
            "fragmented JSON is accumulated and full peer reason is preserved"
        );
    }

    #[test]
    fn uds_acknowledgement_rejects_oversized_peer_payload() {
        let oversized = vec![b' '; 4200];
        let mut reader = ChunkedReader {
            bytes: &oversized,
            chunk_size: 256,
            offset: 0,
        };
        assert!(
            matches!(read_peer_acknowledgement(&mut reader), CrossSessionSendStatus::Unconfirmed { reason } if reason.contains("4096-byte limit"))
        );
    }
}
