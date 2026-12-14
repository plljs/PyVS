//! SendMessage 跨会话 transport 适配器。
//!
//! 将 `poem-remote` 的 `BridgeCrossSessionTransport` / `UdsCrossSessionTransport`
//! 适配为 `poem-tools` 的 `SendMessageCrossSessionTransport` trait。
//!
//! 设计原则：
//! - poem-remote 不依赖 poem-tools（解耦），由本模块做 trait 桥接
//! - Bridge transport 按需创建：只在 bridge 配置存在时实例化
//! - UDS transport 在 Windows 上始终返回平台不可用错误

use std::sync::Arc;

use poem_i18n::t;
use poem_remote::{
    BridgeApiClient, BridgeApiConfig, BridgeCrossSessionTransport, CrossSessionSendRequest,
    CrossSessionSendStatus, UdsCrossSessionTransport,
};
use poem_tools::ToolError;
use poem_tools::additional_tools::{
    SendMessageCrossSessionRequest, SendMessageCrossSessionScheme, SendMessageCrossSessionStatus,
    SendMessageCrossSessionTransport as SendMessageCrossSessionTransportTrait,
};

fn native_send_status(status: CrossSessionSendStatus) -> SendMessageCrossSessionStatus {
    match status {
        CrossSessionSendStatus::Delivered => SendMessageCrossSessionStatus::Delivered,
        CrossSessionSendStatus::Accepted => SendMessageCrossSessionStatus::Accepted,
        CrossSessionSendStatus::Held { reason } => SendMessageCrossSessionStatus::Held { reason },
        CrossSessionSendStatus::Unconfirmed { reason } => {
            SendMessageCrossSessionStatus::Unconfirmed { reason }
        }
        CrossSessionSendStatus::Failed { error } => SendMessageCrossSessionStatus::Failed { error },
        CrossSessionSendStatus::DisconnectedBeforeSend => {
            SendMessageCrossSessionStatus::DisconnectedBeforeSend
        }
    }
}

/// 将 `poem-remote` 的 `BridgeCrossSessionTransport` 包装为
/// `poem-tools` 的 `SendMessageCrossSessionTransport` trait 实现。
#[derive(Debug, Clone)]
pub struct BridgeCrossSessionAdapter {
    inner: BridgeCrossSessionTransport,
}

impl BridgeCrossSessionAdapter {
    /// 从已有的 `BridgeApiClient` 创建适配器。
    pub fn new(client: Arc<std::sync::Mutex<BridgeApiClient>>) -> Self {
        Self {
            inner: BridgeCrossSessionTransport::new(client),
        }
    }

    /// 从 `BridgeApiConfig` 创建适配器。
    ///
    /// 内部创建 `BridgeApiClient` 实例。如果配置不完整（base_url 或 access_token 为空），
    /// 返回 `None`。
    pub fn from_config(config: BridgeApiConfig) -> Option<Self> {
        if config.base_url.trim().is_empty() || config.access_token.trim().is_empty() {
            return None;
        }
        let client = BridgeApiClient::new(config);
        Some(Self::new(Arc::new(std::sync::Mutex::new(client))))
    }

    /// 从配置创建并注入统一网络 Sandbox 门控。
    pub fn from_config_with_network_guard(
        config: BridgeApiConfig,
        network_guard: poem_sandbox::NetworkGuard,
    ) -> Option<Self> {
        if config.base_url.trim().is_empty() || config.access_token.trim().is_empty() {
            return None;
        }
        let client = BridgeApiClient::new(config).with_network_guard(network_guard);
        Some(Self::new(Arc::new(std::sync::Mutex::new(client))))
    }
}

impl SendMessageCrossSessionTransportTrait for BridgeCrossSessionAdapter {
    fn send_text(
        &self,
        request: &SendMessageCrossSessionRequest,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        let remote_request = CrossSessionSendRequest {
            to: request.to.clone(),
            target: request.target.clone(),
            message: request.message.clone(),
            summary: request.summary.clone(),
        };
        match self.inner.send_text(&remote_request) {
            Ok(status) => Ok(native_send_status(status)),
            Err(error) => Ok(SendMessageCrossSessionStatus::Failed { error: Some(error) }),
        }
    }

    fn send_text_with_message_id(
        &self,
        request: &SendMessageCrossSessionRequest,
        message_id: &str,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        let remote_request = CrossSessionSendRequest {
            to: request.to.clone(),
            target: request.target.clone(),
            message: request.message.clone(),
            summary: request.summary.clone(),
        };
        match self
            .inner
            .send_text_with_message_id(&remote_request, message_id)
        {
            Ok(status) => Ok(native_send_status(status)),
            Err(error) => Ok(SendMessageCrossSessionStatus::Failed { error: Some(error) }),
        }
    }
}

/// 将 `poem-remote` 的 `UdsCrossSessionTransport` 包装为
/// `poem-tools` 的 `SendMessageCrossSessionTransport` trait 实现。
#[derive(Debug, Clone)]
pub struct UdsCrossSessionAdapter {
    inner: UdsCrossSessionTransport,
}

impl UdsCrossSessionAdapter {
    /// 从 socket 路径创建适配器。
    pub fn new(socket_path: String) -> Self {
        Self {
            inner: UdsCrossSessionTransport::new(socket_path),
        }
    }
}

impl SendMessageCrossSessionTransportTrait for UdsCrossSessionAdapter {
    fn send_text(
        &self,
        request: &SendMessageCrossSessionRequest,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        let remote_request = CrossSessionSendRequest {
            to: request.to.clone(),
            target: request.target.clone(),
            message: request.message.clone(),
            summary: request.summary.clone(),
        };
        match self.inner.send_text(&remote_request) {
            Ok(status) => Ok(native_send_status(status)),
            Err(error) => Ok(SendMessageCrossSessionStatus::Failed { error: Some(error) }),
        }
    }

    fn send_text_with_message_id(
        &self,
        request: &SendMessageCrossSessionRequest,
        message_id: &str,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        let remote_request = CrossSessionSendRequest {
            to: request.to.clone(),
            target: request.target.clone(),
            message: request.message.clone(),
            summary: request.summary.clone(),
        };
        match self
            .inner
            .send_text_with_message_id(&remote_request, message_id)
        {
            Ok(status) => Ok(native_send_status(status)),
            Err(error) => Ok(SendMessageCrossSessionStatus::Failed { error: Some(error) }),
        }
    }
}

/// 复合跨会话 transport：根据 `SendMessageCrossSessionRequest` 的 `scheme`
/// 路由到 Bridge 或 UDS 适配器。
///
/// 如果某个 scheme 没有对应的 transport，返回 `DisconnectedBeforeSend`。
#[derive(Debug, Clone)]
pub struct CompositeCrossSessionTransport {
    bridge: Option<Arc<dyn SendMessageCrossSessionTransportTrait>>,
    uds: Option<Arc<dyn SendMessageCrossSessionTransportTrait>>,
}

impl CompositeCrossSessionTransport {
    /// 创建复合 transport。
    pub fn new(
        bridge: Option<Arc<dyn SendMessageCrossSessionTransportTrait>>,
        uds: Option<Arc<dyn SendMessageCrossSessionTransportTrait>>,
    ) -> Self {
        Self { bridge, uds }
    }

    /// 仅使用 Bridge transport 的复合 transport。
    pub fn bridge_only(bridge: Arc<dyn SendMessageCrossSessionTransportTrait>) -> Self {
        Self {
            bridge: Some(bridge),
            uds: None,
        }
    }
}

impl SendMessageCrossSessionTransportTrait for CompositeCrossSessionTransport {
    fn send_text(
        &self,
        request: &SendMessageCrossSessionRequest,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        match request.scheme {
            SendMessageCrossSessionScheme::Bridge => {
                if let Some(ref transport) = self.bridge {
                    transport.send_text(request)
                } else {
                    Ok(SendMessageCrossSessionStatus::DisconnectedBeforeSend)
                }
            }
            SendMessageCrossSessionScheme::Uds => {
                if let Some(ref transport) = self.uds {
                    transport.send_text(request)
                } else {
                    Ok(SendMessageCrossSessionStatus::Failed {
                        error: Some(t("cli.crossSession.udsUnavailable")),
                    })
                }
            }
        }
    }

    fn send_text_with_message_id(
        &self,
        request: &SendMessageCrossSessionRequest,
        message_id: &str,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        let transport = match request.scheme {
            SendMessageCrossSessionScheme::Bridge => self.bridge.as_ref(),
            SendMessageCrossSessionScheme::Uds => self.uds.as_ref(),
        };
        match transport {
            Some(transport) => transport.send_text_with_message_id(request, message_id),
            None => self.send_text(request),
        }
    }
}

/// Restore only an explicitly configured environment, as the Bridge poll path does.
/// Construction remains passive: it never registers an environment or sends HTTP.
fn configured_bridge_adapter(
    config: &std::collections::BTreeMap<String, String>,
    bridge_config: BridgeApiConfig,
    network_guard: Option<poem_sandbox::NetworkGuard>,
) -> Option<BridgeCrossSessionAdapter> {
    let mut client = BridgeApiClient::new(bridge_config);
    if let Some(network_guard) = network_guard {
        client = client.with_network_guard(network_guard);
    }
    match (
        config.get("bridge.environmentId"),
        config.get("bridge.environmentSecret"),
    ) {
        (None, None) => {}
        (Some(environment_id), Some(environment_secret)) => {
            if !matches!(
                client.restore_environment_credentials(
                    environment_id.as_str(),
                    environment_secret.as_str(),
                ),
                poem_remote::bridge_api::BridgeApiResult::Ok(())
            ) {
                return None;
            }
        }
        _ => return None,
    }
    Some(BridgeCrossSessionAdapter::new(Arc::new(
        std::sync::Mutex::new(client),
    )))
}

/// 从 CLI 上下文配置构造跨会话 transport。
///
/// 读取 `bridge.apiBaseUrl` 和 `bridge.accessToken` 配置，如果两者都存在
/// 则创建 `BridgeCrossSessionAdapter`，否则返回 `None`。
pub fn cross_session_transport_from_config(
    config: &std::collections::BTreeMap<String, String>,
) -> Option<Arc<dyn SendMessageCrossSessionTransportTrait>> {
    let base_url = config
        .get("bridge.apiBaseUrl")
        .or_else(|| config.get("apiBaseUrl"))
        .or_else(|| config.get("base_url"))?;
    let access_token = config
        .get("bridge.accessToken")
        .or_else(|| config.get("auth.token"))
        .or_else(|| config.get("apiKey"))?;

    if base_url.trim().is_empty() || access_token.trim().is_empty() {
        return None;
    }

    let runner_version = config
        .get("bridge.runnerVersion")
        .cloned()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let timeout = config
        .get("bridge.timeoutMs")
        .and_then(|v| v.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or_else(|| std::time::Duration::from_secs(10));
    let trusted_device_token = config.get("bridge.trustedDeviceToken").cloned();

    let bridge_config = BridgeApiConfig {
        base_url: base_url.clone(),
        access_token: access_token.clone(),
        runner_version,
        timeout,
        trusted_device_token,
    };

    let adapter = configured_bridge_adapter(config, bridge_config, None)?;
    Some(Arc::new(CompositeCrossSessionTransport::bridge_only(
        Arc::new(adapter),
    )))
}

pub fn cross_session_transport_from_config_with_network_guard(
    config: &std::collections::BTreeMap<String, String>,
    network_guard: poem_sandbox::NetworkGuard,
) -> Option<Arc<dyn SendMessageCrossSessionTransportTrait>> {
    let base_url = config
        .get("bridge.apiBaseUrl")
        .or_else(|| config.get("bridge.baseUrl"))
        .or_else(|| config.get("remote.apiBaseUrl"))?;
    let access_token = config
        .get("bridge.accessToken")
        .or_else(|| config.get("auth.token"))
        .or_else(|| config.get("apiKey"))?;
    if base_url.trim().is_empty() || access_token.trim().is_empty() {
        return None;
    }
    let bridge_config = BridgeApiConfig {
        base_url: base_url.clone(),
        access_token: access_token.clone(),
        runner_version: config
            .get("bridge.runnerVersion")
            .cloned()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
        timeout: config
            .get("bridge.timeoutMs")
            .and_then(|value| value.parse::<u64>().ok())
            .map(std::time::Duration::from_millis)
            .unwrap_or_else(|| std::time::Duration::from_secs(10)),
        trusted_device_token: config.get("bridge.trustedDeviceToken").cloned(),
    };
    let adapter = configured_bridge_adapter(config, bridge_config, Some(network_guard))?;
    Some(Arc::new(CompositeCrossSessionTransport::bridge_only(
        Arc::new(adapter),
    )))
}

/// Cross-session delivery is a host-session capability. Child agents use the
/// caller-scoped local Agent runtime for parent/descendant communication and
/// must not inherit the host's bridge credentials or arbitrary UDS routing.
pub fn cross_session_transport_for_agent_context(
    config: &std::collections::BTreeMap<String, String>,
    network_guard: poem_sandbox::NetworkGuard,
    agent_worker_name: Option<&str>,
) -> Option<Arc<dyn SendMessageCrossSessionTransportTrait>> {
    if agent_worker_name.is_some() {
        return None;
    }
    cross_session_transport_from_config_with_network_guard(config, network_guard)
}

#[cfg(test)]
#[path = "cross_session_transport_regression_tests.rs"]
mod invocation_regression_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_adapter_maps_delivered() {
        // 使用 mock BridgeApiClient 测试状态映射
        let config = BridgeApiConfig {
            base_url: "https://mock.test".to_string(),
            access_token: "test-token".to_string(),
            ..Default::default()
        };
        let client = BridgeApiClient::new(config);
        // mock 模式下 send_session_event 返回 Ok
        let adapter = BridgeCrossSessionAdapter::new(Arc::new(std::sync::Mutex::new(client)));
        let request = SendMessageCrossSessionRequest {
            to: "bridge:session-123".to_string(),
            target: "session-123".to_string(),
            scheme: SendMessageCrossSessionScheme::Bridge,
            message: "hello".to_string(),
            summary: Some("greeting".to_string()),
        };
        // mock 模式下未注册环境，应返回 DisconnectedBeforeSend
        let result = adapter.send_text(&request).unwrap();
        assert!(
            matches!(
                result,
                SendMessageCrossSessionStatus::DisconnectedBeforeSend
            ),
            "unregistered bridge should return DisconnectedBeforeSend, got {:?}",
            result
        );
    }

    #[test]
    fn composite_routes_bridge_scheme() {
        let config = BridgeApiConfig {
            base_url: "https://mock.test".to_string(),
            access_token: "test-token".to_string(),
            ..Default::default()
        };
        let client = BridgeApiClient::new(config);
        let bridge_adapter = Arc::new(BridgeCrossSessionAdapter::new(Arc::new(
            std::sync::Mutex::new(client),
        )));
        let composite = CompositeCrossSessionTransport::bridge_only(bridge_adapter);
        let request = SendMessageCrossSessionRequest {
            to: "bridge:session-456".to_string(),
            target: "session-456".to_string(),
            scheme: SendMessageCrossSessionScheme::Bridge,
            message: "test".to_string(),
            summary: None,
        };
        let result = composite.send_text(&request).unwrap();
        assert!(matches!(
            result,
            SendMessageCrossSessionStatus::DisconnectedBeforeSend
        ));
    }

    #[test]
    fn composite_returns_failed_for_uds_without_transport() {
        let composite = CompositeCrossSessionTransport::new(None, None);
        let request = SendMessageCrossSessionRequest {
            to: "uds:/tmp/poem.sock".to_string(),
            target: "/tmp/poem.sock".to_string(),
            scheme: SendMessageCrossSessionScheme::Uds,
            message: "test".to_string(),
            summary: None,
        };
        let result = composite.send_text(&request).unwrap();
        assert!(matches!(
            result,
            SendMessageCrossSessionStatus::Failed { .. }
        ));
    }

    #[test]
    fn cross_session_transport_from_config_returns_none_without_credentials() {
        let config = std::collections::BTreeMap::new();
        assert!(cross_session_transport_from_config(&config).is_none());
    }

    #[test]
    fn cross_session_transport_from_config_returns_some_with_credentials() {
        let mut config = std::collections::BTreeMap::new();
        config.insert(
            "bridge.apiBaseUrl".to_string(),
            "https://api.test".to_string(),
        );
        config.insert("bridge.accessToken".to_string(), "test-token".to_string());
        assert!(cross_session_transport_from_config(&config).is_some());
    }

    #[test]
    fn cross_session_transport_is_not_granted_to_child_agents() {
        let config = std::collections::BTreeMap::from([
            (
                "bridge.apiBaseUrl".to_string(),
                "https://bridge.test".to_string(),
            ),
            ("bridge.accessToken".to_string(), "host-secret".to_string()),
        ]);

        assert!(
            cross_session_transport_for_agent_context(
                &config,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkSandboxPolicy::DenyAll),
                Some("child-agent"),
            )
            .is_none()
        );
        assert!(
            cross_session_transport_for_agent_context(
                &config,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkSandboxPolicy::DenyAll),
                None,
            )
            .is_some()
        );
    }
}
