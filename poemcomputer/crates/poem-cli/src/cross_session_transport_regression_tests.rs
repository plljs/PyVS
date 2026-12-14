use super::*;
use poem_protocol::{ToolUse, ToolUseId};
use poem_tools::Tool;
use poem_tools::additional_tools::SendMessageTool;
use std::collections::BTreeMap;
use std::sync::Mutex;

type RecordedSend = (SendMessageCrossSessionRequest, Option<String>);

#[derive(Debug)]
struct RecordingTransport {
    calls: Mutex<Vec<RecordedSend>>,
    status: SendMessageCrossSessionStatus,
}

impl RecordingTransport {
    fn new(status: SendMessageCrossSessionStatus) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            status,
        }
    }
}

impl SendMessageCrossSessionTransportTrait for RecordingTransport {
    fn send_text(
        &self,
        request: &SendMessageCrossSessionRequest,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        self.calls.lock().unwrap().push((request.clone(), None));
        Ok(self.status.clone())
    }

    fn send_text_with_message_id(
        &self,
        request: &SendMessageCrossSessionRequest,
        message_id: &str,
    ) -> Result<SendMessageCrossSessionStatus, ToolError> {
        self.calls
            .lock()
            .unwrap()
            .push((request.clone(), Some(message_id.to_owned())));
        Ok(self.status.clone())
    }
}

fn request(scheme: SendMessageCrossSessionScheme) -> SendMessageCrossSessionRequest {
    let (to, target) = match scheme {
        SendMessageCrossSessionScheme::Bridge => ("bridge:cse_target", "cse_target"),
        SendMessageCrossSessionScheme::Uds => ("uds:/tmp/poem-test.sock", "/tmp/poem-test.sock"),
    };
    SendMessageCrossSessionRequest {
        to: to.into(),
        target: target.into(),
        scheme,
        message: "中文报告 👋\nreview complete".into(),
        summary: Some("review".into()),
    }
}

fn config(base_url: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("bridge.apiBaseUrl".into(), base_url.into()),
        ("bridge.accessToken".into(), "test-access-token".into()),
        ("bridge.environmentId".into(), "env-test".into()),
        (
            "bridge.environmentSecret".into(),
            "test-environment-secret".into(),
        ),
    ])
}

fn send_call(id: &str) -> ToolUse {
    let request = request(SendMessageCrossSessionScheme::Bridge);
    ToolUse::new(
        ToolUseId::new(id).unwrap(),
        "SendMessage",
        serde_json::json!({
            "to": request.to, "message": request.message, "summary": request.summary,
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn composite_preserves_identified_and_legacy_routes_and_peer_statuses() {
    let statuses = [
        SendMessageCrossSessionStatus::Delivered,
        SendMessageCrossSessionStatus::Accepted,
        SendMessageCrossSessionStatus::Held {
            reason: Some("review pending".into()),
        },
        SendMessageCrossSessionStatus::Unconfirmed {
            reason: "ack timed out".into(),
        },
        SendMessageCrossSessionStatus::Failed {
            error: Some("refused".into()),
        },
        SendMessageCrossSessionStatus::DisconnectedBeforeSend,
    ];
    for status in statuses {
        for scheme in [
            SendMessageCrossSessionScheme::Bridge,
            SendMessageCrossSessionScheme::Uds,
        ] {
            let bridge = Arc::new(RecordingTransport::new(status.clone()));
            let uds = Arc::new(RecordingTransport::new(status.clone()));
            let composite =
                CompositeCrossSessionTransport::new(Some(bridge.clone()), Some(uds.clone()));
            let transport: &dyn SendMessageCrossSessionTransportTrait = &composite;
            let request = request(scheme);
            assert_eq!(
                transport
                    .send_text_with_message_id(&request, "cross-session:exact-id")
                    .unwrap(),
                status
            );
            assert_eq!(transport.send_text(&request).unwrap(), status);
            let (selected, other) = match scheme {
                SendMessageCrossSessionScheme::Bridge => (&bridge, &uds),
                SendMessageCrossSessionScheme::Uds => (&uds, &bridge),
            };
            assert_eq!(
                *selected.calls.lock().unwrap(),
                [
                    (request.clone(), Some("cross-session:exact-id".into())),
                    (request, None),
                ]
            );
            assert!(other.calls.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn composite_preserves_legacy_only_adapters_missing_routes_and_errors() {
    #[derive(Debug)]
    struct LegacyOnly(Arc<RecordingTransport>);
    impl SendMessageCrossSessionTransportTrait for LegacyOnly {
        fn send_text(
            &self,
            request: &SendMessageCrossSessionRequest,
        ) -> Result<SendMessageCrossSessionStatus, ToolError> {
            self.0.send_text(request)
        }
    }
    #[derive(Debug)]
    struct Refused;
    impl SendMessageCrossSessionTransportTrait for Refused {
        fn send_text(
            &self,
            _: &SendMessageCrossSessionRequest,
        ) -> Result<SendMessageCrossSessionStatus, ToolError> {
            Err(ToolError::InvalidInput {
                reason: "legacy adapter refused".into(),
            })
        }
    }
    let bridge_request = request(SendMessageCrossSessionScheme::Bridge);
    let legacy = Arc::new(RecordingTransport::new(
        SendMessageCrossSessionStatus::Accepted,
    ));
    let composite =
        CompositeCrossSessionTransport::bridge_only(Arc::new(LegacyOnly(legacy.clone())));
    assert_eq!(
        composite
            .send_text_with_message_id(&bridge_request, "cross-session:one")
            .unwrap(),
        SendMessageCrossSessionStatus::Accepted
    );
    assert_eq!(
        *legacy.calls.lock().unwrap(),
        [(bridge_request.clone(), None)]
    );
    let refused = CompositeCrossSessionTransport::bridge_only(Arc::new(Refused));
    assert!(
        refused
            .send_text_with_message_id(&bridge_request, "cross-session:two")
            .unwrap_err()
            .to_string()
            .contains("legacy adapter refused")
    );
    let absent = CompositeCrossSessionTransport::new(None, None);
    assert_eq!(
        absent
            .send_text_with_message_id(&bridge_request, "cross-session:three")
            .unwrap(),
        absent.send_text(&bridge_request).unwrap()
    );
    let uds = request(SendMessageCrossSessionScheme::Uds);
    assert_eq!(
        absent
            .send_text_with_message_id(&uds, "cross-session:four")
            .unwrap(),
        absent.send_text(&uds).unwrap()
    );
}

#[test]
fn configured_bridge_rejects_partial_or_invalid_environment_credentials() {
    let mut incomplete = Vec::new();
    for field in ["bridge.environmentId", "bridge.environmentSecret"] {
        let mut value = config("https://bridge.invalid");
        value.remove(field);
        incomplete.push(value);
    }
    for (field, value) in [
        ("bridge.environmentId", ""),
        ("bridge.environmentId", "../env"),
        ("bridge.environmentId", "env with spaces"),
        ("bridge.environmentSecret", "  "),
    ] {
        let mut values = config("https://bridge.invalid");
        values.insert(field.into(), value.into());
        incomplete.push(values);
    }
    for values in incomplete {
        assert!(cross_session_transport_from_config(&values).is_none());
        assert!(
            cross_session_transport_from_config_with_network_guard(
                &values,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkSandboxPolicy::DenyAll)
            )
            .is_none()
        );
    }
    // Keep the old passive/unregistered behavior when neither environment key exists.
    let mut legacy = config("https://bridge.invalid");
    legacy.remove("bridge.environmentId");
    legacy.remove("bridge.environmentSecret");
    for transport in [
        cross_session_transport_from_config(&legacy).unwrap(),
        cross_session_transport_from_config_with_network_guard(
            &legacy,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkSandboxPolicy::DenyAll),
        )
        .unwrap(),
    ] {
        assert_eq!(
            transport
                .send_text_with_message_id(
                    &request(SendMessageCrossSessionScheme::Bridge),
                    "cross-session:unregistered"
                )
                .unwrap(),
            SendMessageCrossSessionStatus::DisconnectedBeforeSend
        );
    }
}

#[test]
fn configured_send_message_reaches_http_with_exact_retry_ids_and_legacy_shape() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            use wiremock::matchers::{header, method, path};
            use wiremock::{Mock, MockServer, ResponseTemplate};
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/v1/sessions/session_target/events"))
                .and(header("authorization", "Bearer test-access-token"))
                .respond_with(ResponseTemplate::new(200))
                .expect(8)
                .mount(&server)
                .await;
            let values = config(&server.uri());
            let outputs = tokio::task::spawn_blocking(move || {
                let mut outputs = Vec::new();
                for guarded in [false, true] {
                    let transport = if guarded {
                        cross_session_transport_for_agent_context(
                            &values,
                            poem_sandbox::NetworkGuard::new(
                                poem_sandbox::NetworkSandboxPolicy::AllowAll,
                            )
                            .with_loopback_for_tests(),
                            None,
                        )
                    } else {
                        cross_session_transport_from_config(&values)
                    }
                    .unwrap();
                    let tool = SendMessageTool::with_cross_session_transport(transport.clone());
                    for id in ["send-report", "send-report", "send-report-new-call"] {
                        let result = tool.execute(&send_call(id)).unwrap();
                        let output: serde_json::Value =
                            serde_json::from_str(&result.result.content).unwrap();
                        assert_eq!(output["delivery_status"], "accepted");
                        assert_eq!(output["success"], true);
                        outputs.push(output);
                    }
                    assert_eq!(
                        transport
                            .send_text(&request(SendMessageCrossSessionScheme::Bridge))
                            .unwrap(),
                        SendMessageCrossSessionStatus::Accepted
                    );
                }
                outputs
            })
            .await
            .unwrap();
            let received = server.received_requests().await.unwrap();
            assert_eq!(received.len(), 8);
            for (group, calls) in received.chunks_exact(4).enumerate() {
                let outputs = &outputs[group * 3..group * 3 + 3];
                assert_eq!(outputs[0]["message_id"], outputs[1]["message_id"]);
                assert_ne!(outputs[1]["message_id"], outputs[2]["message_id"]);
                for (index, call) in calls.iter().enumerate() {
                    let body: serde_json::Value = serde_json::from_slice(&call.body).unwrap();
                    let payload = &body["events"][0]["payload"];
                    assert_eq!(body["events"][0]["type"], "send_message");
                    assert_eq!(
                        payload["text"],
                        request(SendMessageCrossSessionScheme::Bridge).message
                    );
                    assert_eq!(payload["summary"], "review");
                    if index < 3 {
                        assert_eq!(payload["message_id"], outputs[index]["message_id"]);
                    } else {
                        assert!(payload.get("message_id").is_none());
                    }
                    assert!(
                        !String::from_utf8_lossy(&call.body).contains("test-environment-secret")
                    );
                }
            }
        });
}

#[test]
fn configured_send_message_retains_network_denial_and_child_isolation_without_http() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let server = wiremock::MockServer::start().await;
            let values = config(&server.uri());
            tokio::task::spawn_blocking(move || {
                let guard =
                    poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkSandboxPolicy::DenyAll)
                        .with_loopback_for_tests();
                assert!(
                    cross_session_transport_for_agent_context(
                        &values,
                        guard.clone(),
                        Some("child-agent")
                    )
                    .is_none()
                );
                let transport =
                    cross_session_transport_for_agent_context(&values, guard, None).unwrap();
                let result = SendMessageTool::with_cross_session_transport(transport)
                    .execute(&send_call("network-denied"))
                    .unwrap();
                let output: serde_json::Value =
                    serde_json::from_str(&result.result.content).unwrap();
                assert_eq!(output["success"], false);
                assert!(
                    output["message_id"]
                        .as_str()
                        .unwrap()
                        .starts_with("cross-session:")
                );
                assert!(!result.result.content.contains("test-environment-secret"));
            })
            .await
            .unwrap();
            assert!(server.received_requests().await.unwrap().is_empty());
        });
}
