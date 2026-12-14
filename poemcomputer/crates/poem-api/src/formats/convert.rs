//! Canonical history preserves opaque provider reasoning as local state.
//! Only matching endpoint/account/model/protocol scopes may replay that state.
//! Switching protocols never converts ciphertext into a foreign signature.
//! Legacy envelope helpers remain solely for compatibility with stored data.

use poem_protocol::Message;
use serde_json::Value;

/// Legacy on-disk reasoning envelope marker. Never emit it as a native provider signature.
///
/// The prefix keeps the value on a single line (Anthropic signatures are
/// opaque base64/base32 strings; gateways only echo them back verbatim), and
/// lets the reader distinguish a bridged reason blob from a genuine signature
/// echoed by an Anthropic-native provider.
const REASONING_ENVELOPE_PREFIX: &str = "__poem_reasoning__:";

/// Encode an opaque Responses `reasoning` payload into an Anthropic-style
/// `thinking.signature` string.
///
/// `encrypted_content` may itself be a JSON string or object. Whatever form the
/// upstream used, we normalize it into a single-line JSON value so the binder
/// never has to guess.
pub fn reasoning_signature_envelope(encrypted_content: &Value) -> String {
    let body = match encrypted_content {
        Value::String(s) => serde_json::json!(s),
        other => other.clone(),
    };
    format!(
        "{}{}",
        REASONING_ENVELOPE_PREFIX,
        serde_json::to_string(&body).unwrap_or_else(|_| "\"\"".to_string())
    )
}

/// Decode a `thinking.signature` back into its opaque payload, if it was
/// wrapped by [`reasoning_signature_envelope`].
pub fn reasoning_payload_from_signature(signature: &str) -> Option<Value> {
    let rest = signature
        .trim_start()
        .strip_prefix(REASONING_ENVELOPE_PREFIX)?;
    // The envelope is always a single compact JSON value; parse and unwrap a
    // top-level string back into its string form.
    let parsed: Value = serde_json::from_str(rest).ok()?;
    match parsed {
        Value::String(s) => Some(Value::String(s)),
        other => Some(other),
    }
}

/// Whether a `signature` string carries a bridged reasoning payload rather
/// than a genuine provider signature.
pub fn is_reasoning_envelope(signature: &str) -> bool {
    signature
        .trim_start()
        .starts_with(REASONING_ENVELOPE_PREFIX)
}

/// Convert a canonical message history into a protocol-agnostic sequence used
/// by every wire-shape builder.
///
/// This is the single reader of canonical blocks. Individual wire formats only
/// re-shape this sequence (OpenAI `input` array vs Anthropic/OpenAI-chat
/// `messages` array); the blocks themselves and their ordering never change, so
/// switching formats preserves the conversation exactly.
pub fn canonical_sequence(messages: &[Message]) -> Vec<&poem_protocol::ContentBlock> {
    messages.iter().flat_map(|m| m.content.iter()).collect()
}

/// Images returned by a tool are forwarded as labelled multimodal user input.
/// This works for Chat and Responses without putting unsupported image values
/// in a text-only tool-result field. Preserve the call ID in the label.
pub fn tool_result_image_blocks(
    blocks: &[poem_protocol::ContentBlock],
) -> Vec<poem_protocol::ContentBlock> {
    use poem_protocol::{ContentBlock, ToolResultContentBlock};
    let mut images = Vec::new();
    for block in blocks {
        if let ContentBlock::ToolResultBlocks {
            tool_use_id,
            content,
            ..
        } = block
        {
            for part in content {
                if let ToolResultContentBlock::Image { media_type, data } = part {
                    images.push(ContentBlock::Text {
                        text: format!("[Image from tool result {}]", tool_use_id.as_str()),
                    });
                    images.push(ContentBlock::Image {
                        media_type: media_type.clone(),
                        data: data.clone(),
                        detail: None,
                    });
                }
            }
        }
    }
    images
}

/// Best-effort number of opaque reasoning runs present on a canonical history.
/// Used for diagnostics; forward compatibility is safe when this is an
/// underestimate.
pub fn opaque_reasoning_count(messages: &[Message]) -> usize {
    messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter(|b| matches!(b, poem_protocol::ContentBlock::Thinking { .. }))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_envelope_roundtrip_string() {
        let payload = Value::String("encrypted_blob===".to_string());
        let envelope = reasoning_signature_envelope(&payload);
        assert!(is_reasoning_envelope(&envelope));
        assert!(envelope.starts_with("__poem_reasoning__:"));
        // Single line, safe to embed in a signature field.
        assert!(!envelope.contains('\n'));
        let back = reasoning_payload_from_signature(&envelope).unwrap();
        assert_eq!(back, payload);
    }

    #[test]
    fn reasoning_envelope_roundtrip_object() {
        let payload = serde_json::json!({ "blob": "abc", "version": 1 });
        let envelope = reasoning_signature_envelope(&payload);
        let back = reasoning_payload_from_signature(&envelope).unwrap();
        assert_eq!(back, payload);
    }

    #[test]
    fn genuine_signature_is_left_alone() {
        let genuine = "wh_AbCdEf0123456789";
        assert!(!is_reasoning_envelope(genuine));
        assert!(reasoning_payload_from_signature(genuine).is_none());
    }

    #[test]
    fn canonical_sequence_flatmaps_all_messages() {
        use poem_protocol::{ContentBlock, Message, MessageRole};
        let messages = vec![
            Message::text(MessageRole::User, "hi"),
            Message::new(
                MessageRole::Assistant,
                vec![
                    ContentBlock::Thinking {
                        thinking: "hmm".to_string(),
                        state: None,
                    },
                    ContentBlock::Text {
                        text: "hello".to_string(),
                    },
                ],
            ),
        ];
        let seq = canonical_sequence(&messages);
        assert_eq!(seq.len(), 3);
        assert_eq!(opaque_reasoning_count(&messages), 1);
    }
}

/// Bind opaque replay state to an account, endpoint, model and wire format.
/// Store only a digest; credentials never enter session history.
pub fn reasoning_scope(
    config: &crate::provider::RealProviderConfig,
    model: &str,
    format: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for value in [
        config.base_url.trim_end_matches('/'),
        config.provider_name.as_str(),
        config.api_key.as_str(),
        model,
        format,
    ] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub fn bind_response_state(
    mut response: crate::ModelStreamResponse,
    scope: &str,
) -> crate::ModelStreamResponse {
    for event in &mut response.events {
        if let poem_protocol::QueryEvent::Message { message } = event {
            for block in &mut message.content {
                if let poem_protocol::ContentBlock::Thinking {
                    state: Some(state), ..
                } = block
                {
                    if state.scope.is_empty() {
                        state.scope = scope.into();
                    }
                }
            }
        }
    }
    response
}

#[cfg(test)]
mod cross_protocol_tests {
    use super::super::ApiFormat;
    use super::super::normalize::{normalize_history_for_protocol, validate_history_for_protocol};
    use super::super::responses::build_responses_request;
    use super::*;
    use crate::ModelRequest;
    use crate::provider::RealProviderConfig;
    use poem_protocol::{
        ContentBlock, MessageRole, ProviderReasoningState, SessionId, ToolResultContentBlock,
        ToolUseId,
    };
    use serde_json::json;

    const ALL_FORMATS: [ApiFormat; 3] = [
        ApiFormat::Anthropic,
        ApiFormat::OpenAiChat,
        ApiFormat::OpenAiResponses,
    ];
    const MODEL: &str = "gpt-5";

    fn tid(id: &str) -> ToolUseId {
        ToolUseId::new(id).unwrap()
    }

    fn thinking(text: &str, format: &str, scope: &str, value: Value) -> ContentBlock {
        ContentBlock::Thinking {
            thinking: text.into(),
            state: Some(ProviderReasoningState {
                format: format.into(),
                scope: scope.into(),
                value,
            }),
        }
    }

    fn image() -> ContentBlock {
        ContentBlock::Image {
            media_type: "image/png".into(),
            data: "ZmFrZQ==".into(),
            detail: None,
        }
    }

    /// Mixed history: image in user input, Anthropic-origin thinking, paired
    /// tool calls (one with a structured image result), and a foreign-account
    /// Responses reasoning item.
    fn mixed_history() -> Vec<Message> {
        let anthropic_scope = reasoning_scope(&RealProviderConfig::default(), MODEL, "anthropic");
        vec![
            Message::new(
                MessageRole::User,
                vec![
                    ContentBlock::Text {
                        text: "look at this".into(),
                    },
                    image(),
                ],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![
                    thinking(
                        "SECRET-THOUGHT-xyz",
                        "anthropic",
                        &anthropic_scope,
                        json!({"signature": "SIG-anthropic-abc"}),
                    ),
                    ContentBlock::Text {
                        text: "reading".into(),
                    },
                    ContentBlock::ToolUse {
                        id: tid("toolu_01"),
                        name: "Read".into(),
                        input_json: r#"{"path":"a.png"}"#.into(),
                    },
                ],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResultBlocks {
                    tool_use_id: tid("toolu_01"),
                    content: vec![
                        ToolResultContentBlock::Text { text: "ok".into() },
                        ToolResultContentBlock::Image {
                            media_type: "image/png".into(),
                            data: "ZmFrZQ==".into(),
                        },
                    ],
                    is_error: false,
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![
                    thinking(
                        "OTHER-ACCOUNT-THOUGHT",
                        "openai_responses",
                        "other-account-scope",
                        json!({"type": "reasoning", "id": "rs_OTHER_ACCOUNT", "encrypted_content": "OTHER-CIPHER"}),
                    ),
                    ContentBlock::ToolUse {
                        id: tid("toolu_02"),
                        name: "Exec".into(),
                        input_json: r#"{"cmd":"ls"}"#.into(),
                    },
                ],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: tid("toolu_02"),
                    content: "file.txt".into(),
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::User, "done"),
        ]
    }

    fn responses_body(history: &[Message]) -> Value {
        let normalized =
            normalize_history_for_protocol(ApiFormat::OpenAiResponses, history).expect("normalize");
        let request =
            ModelRequest::new(SessionId::new("cross-protocol").unwrap(), MODEL, normalized)
                .unwrap();
        build_responses_request(&request, &RealProviderConfig::default())
            .expect("responses request builds")
    }

    fn input_items(body: &Value) -> Vec<Value> {
        body["input"].as_array().expect("input array").clone()
    }

    fn wire_call_ids(input: &[Value], kind: &str) -> Vec<String> {
        input
            .iter()
            .filter(|item| item["type"] == kind)
            .map(|item| item["call_id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn cross_protocol_mixed_history_converts_for_every_format_without_panic() {
        let history = mixed_history();
        for format in ALL_FORMATS {
            let normalized = normalize_history_for_protocol(format, &history)
                .unwrap_or_else(|error| panic!("{format:?}: {error}"));
            assert_eq!(normalized.len(), history.len());
            validate_history_for_protocol(format, &normalized)
                .unwrap_or_else(|error| panic!("{format:?}: {error}"));
        }
        let body = responses_body(&history);
        assert!(!input_items(&body).is_empty());
    }

    #[test]
    fn cross_protocol_tool_call_ids_pair_one_to_one_on_responses_wire() {
        let body = responses_body(&mixed_history());
        let input = input_items(&body);
        let calls = wire_call_ids(&input, "function_call");
        let outputs = wire_call_ids(&input, "function_call_output");
        assert_eq!(calls, vec!["toolu_01", "toolu_02"]);
        assert_eq!(outputs, calls);
    }

    #[test]
    fn cross_protocol_foreign_thinking_is_not_replayed_on_responses() {
        let body = responses_body(&mixed_history());
        let wire = serde_json::to_string(&body).unwrap();
        for leaked in [
            "SECRET-THOUGHT-xyz",
            "SIG-anthropic-abc",
            "OTHER-ACCOUNT-THOUGHT",
            "rs_OTHER_ACCOUNT",
            "OTHER-CIPHER",
        ] {
            assert!(!wire.contains(leaked), "foreign reasoning leaked: {leaked}");
        }
        assert!(
            !input_items(&body)
                .iter()
                .any(|item| item["type"] == "reasoning")
        );
    }

    #[test]
    fn cross_protocol_same_scope_native_reasoning_still_replays_on_responses() {
        // Positive control: the same scope must replay, otherwise the negative
        // assertions above would pass vacuously.
        let scope = reasoning_scope(&RealProviderConfig::default(), MODEL, "openai_responses");
        let native = json!({"type": "reasoning", "id": "rs_NATIVE", "summary": [], "encrypted_content": "NATIVE-CIPHER"});
        let history = vec![
            Message::text(MessageRole::User, "hi"),
            Message::new(
                MessageRole::Assistant,
                vec![thinking(
                    "hidden",
                    "openai_responses",
                    &scope,
                    native.clone(),
                )],
            ),
            Message::text(MessageRole::User, "again"),
        ];
        let body = responses_body(&history);
        assert!(input_items(&body).iter().any(|item| item == &native));
    }

    #[test]
    fn cross_protocol_orphan_result_from_other_protocol_is_labelled_not_paired() {
        let history = vec![
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: tid("toolu_legacy"),
                    content: "old output".into(),
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::User, "continue"),
        ];
        for format in ALL_FORMATS {
            let normalized = normalize_history_for_protocol(format, &history).unwrap();
            assert!(
                !normalized.iter().flat_map(|m| &m.content).any(|b| matches!(
                    b,
                    ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
                ))
            );
        }
        let body = responses_body(&history);
        assert!(wire_call_ids(&input_items(&body), "function_call_output").is_empty());
        let wire = serde_json::to_string(&body).unwrap();
        assert!(wire.contains("toolu_legacy") && wire.contains("old output"));
    }

    #[test]
    fn cross_protocol_unpaired_tool_call_is_rejected_for_every_format() {
        let history = vec![
            Message::text(MessageRole::User, "run it"),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: tid("toolu_pending"),
                    name: "Exec".into(),
                    input_json: "{}".into(),
                }],
            ),
        ];
        for format in ALL_FORMATS {
            assert!(
                normalize_history_for_protocol(format, &history).is_err(),
                "{format:?} accepted an unpaired tool call"
            );
        }
    }

    #[test]
    fn cross_protocol_images_survive_into_responses_input_with_call_labels() {
        let body = responses_body(&mixed_history());
        let wire = serde_json::to_string(&body).unwrap();
        assert!(wire.contains("input_image"));
        assert!(wire.contains("data:image/png;base64,ZmFrZQ=="));
        assert!(wire.contains("[Image from tool result toolu_01]"));
    }

    #[test]
    fn cross_protocol_error_result_keeps_call_id_on_responses_wire() {
        let history = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: tid("toolu_err"),
                    name: "Exec".into(),
                    input_json: "{}".into(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: tid("toolu_err"),
                    content: "boom".into(),
                    is_error: true,
                }],
            ),
        ];
        let body = responses_body(&history);
        let input = input_items(&body);
        let output = input
            .iter()
            .find(|item| item["type"] == "function_call_output")
            .expect("function_call_output present");
        assert_eq!(output["call_id"], "toolu_err");
        assert_eq!(output["output"], "[error] boom");
    }
}
