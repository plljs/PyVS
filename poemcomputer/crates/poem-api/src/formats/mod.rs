//! API protocol formats abstraction.
//!
//! This module provides kernel-level protocol detection, routing, and conversion.
//! It supports four wire-protocol families of the underlying gateway/proxy,
//! mirroring cc-switch's `apiFormat` model:
//! - **`auto`** (default): the wire protocol is resolved per-request from the
//!   explicit config value, the base URL path, the model name, then the
//!   provider-family fallback.
//! - **Anthropic Messages API** (`/v1/messages`)
//! - **OpenAI Chat Completions API** (`/v1/chat/completions`)
//! - **OpenAI Responses API** (`/v1/responses`)
//!
//! Conversion between these protocols is centralized here (rather than spread
//! across the provider), so a session accumulated under one protocol can be
//! replayed losslessly under another: the provider always reads and writes the
//! canonical [`Message`] history, and only the wire-shaped payload builder /
//! response parser differ per `ApiFormat`.

pub mod convert;
pub mod normalize;
pub mod responses;

use poem_protocol::Message;
use std::fmt;

/// The wire protocol a provider speaks, plus the `auto` sentinel.
///
/// This is the protocol-agnostic selection. Every provider request is first
/// resolved to a concrete [`ApiFormat`] (via [`ResolvedFormat::detect`]); the
/// provider then builds payload and parses responses accordingly. Changing the
/// provider never mutates the canonical message history; it only changes which
/// `ApiFormat` converts those messages, so mid-session switching is safe by
/// construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiFormat {
    /// Auto-detect the wire protocol per request (default).
    Auto,
    /// Anthropic Messages API at `/v1/messages`.
    Anthropic,
    /// OpenAI Chat Completions API at `/v1/chat/completions`.
    OpenAiChat,
    /// OpenAI Responses API at `/v1/responses`.
    OpenAiResponses,
}

impl fmt::Display for ApiFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ApiFormat {
    /// Stable string identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            ApiFormat::Auto => "auto",
            ApiFormat::Anthropic => "anthropic",
            ApiFormat::OpenAiChat => "openai",
            ApiFormat::OpenAiResponses => "responses",
        }
    }

    /// Parse from the explicit `api.format`/`api.provider` config value.
    ///
    /// `auto` and empty strings resolve to [`ApiFormat::Auto`] so the caller can
    /// fall back to URL/model detection; concrete names (`anthropic`, `openai`,
    /// `responses`) resolve to their protocol directly.
    pub fn from_config_str(s: &str) -> Option<Self> {
        let normalized = s.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "auto" => Some(ApiFormat::Auto),
            "anthropic" | "claude" | "messages" | "anthropic_messages" => {
                Some(ApiFormat::Anthropic)
            }
            "chat"
            | "openai"
            | "openai-chat"
            | "openai_chat"
            | "chatgpt"
            | "completions"
            | "chat-completions"
            | "openai_chat_completions" => Some(ApiFormat::OpenAiChat),
            "responses" | "openai-responses" | "openai_responses" | "responsive"
            | "chatresponse" | "chat_response" => Some(ApiFormat::OpenAiResponses),
            _ => None,
        }
    }

    /// Infer the format from the base URL path suffix.
    pub fn from_url(base_url: &str) -> Option<Self> {
        let parsed = reqwest::Url::parse(base_url.trim()).ok()?;
        let path = parsed.path().trim_end_matches('/').to_ascii_lowercase();
        if path.ends_with("/responses") {
            Some(ApiFormat::OpenAiResponses)
        } else if path.ends_with("/chat/completions") {
            Some(ApiFormat::OpenAiChat)
        } else if path.ends_with("/messages") {
            Some(ApiFormat::Anthropic)
        } else {
            None
        }
    }

    /// Try parsing a Responses-API-only provider name/model pair.
    ///
    /// Returns `Some(OpenAiResponses)` when the provider is known to be
    /// Responses-only (e.g. `gpt-5*`, `codex*`, `o-series`) and the request
    /// should therefore be routed to `/v1/responses` regardless of a generic
    /// OpenAI-compatible `base_url`.
    pub fn from_responses_provider(model: &str) -> Option<Self> {
        let lower = model.trim().to_ascii_lowercase();
        if lower.starts_with("codex-")
            || lower.starts_with("gpt-5")
            || lower.starts_with("o1-")
            || lower.starts_with("o3-")
            || lower.starts_with("o4-")
            || lower == "o1"
            || lower == "o3"
            || lower == "o4"
        {
            Some(ApiFormat::OpenAiResponses)
        } else {
            None
        }
    }

    pub fn is_anthropic(self) -> bool {
        self == ApiFormat::Anthropic
    }

    pub fn is_openai(self) -> bool {
        matches!(self, ApiFormat::OpenAiChat | ApiFormat::OpenAiResponses)
    }

    pub fn is_chat(self) -> bool {
        self == ApiFormat::OpenAiChat
    }

    pub fn is_responses(self) -> bool {
        self == ApiFormat::OpenAiResponses
    }
}

/// Resolved routing decision for one model request.
#[derive(Debug)]
pub struct ResolvedFormat {
    pub format: ApiFormat,
}

impl ResolvedFormat {
    /// Return the canonical `ApiFormat` to use for a request.
    ///
    /// Resolution precedence (cc-switch-aligned):
    /// 1. Explicit `api.format` config value. Unambiguous names
    ///    (`anthropic`, `responses`) win outright. `openai` is generic
    ///    (it could mean Chat *or* Responses), so it defers to the
    ///    base-URL path suffix for precision. `auto`/empty falls through.
    /// 2. URL path suffix (`/v1/responses` or `/v1/chat/completions`) on the base
    ///    URL — strong signals for the two OpenAI families.
    /// 3. Responses-only model name (`codex-*`, `gpt-5*`, `o*-*`).
    /// 4. Provider-name fallback classification (OpenAI-compatible vs Anthropic
    ///    family).
    pub fn detect(
        explicit_format: Option<&str>,
        base_url: &str,
        provider_name: &str,
        model: &str,
    ) -> ResolvedFormat {
        // 1. explicit config value. Unambiguous names win outright.
        //    `openai` is generic — it still means "OpenAI family", so a precise
        //    base-URL path (responses vs chat) decides; a bare `/v1` URL with no
        //    path signal defaults to Chat (never the Anthropic fallback below).
        if let Some(format) = explicit_format.and_then(ApiFormat::from_config_str) {
            match format {
                ApiFormat::Auto => {} // fall through to URL/model/provider detection.
                ApiFormat::Anthropic | ApiFormat::OpenAiResponses => {
                    return ResolvedFormat { format };
                }
                ApiFormat::OpenAiChat => {
                    if let Some(precise) = ApiFormat::from_url(base_url) {
                        return ResolvedFormat { format: precise };
                    }
                    return ResolvedFormat { format };
                }
            }
        }
        // 2. URL path suffix (OpenAI families only).
        if let Some(format) = ApiFormat::from_url(base_url) {
            return ResolvedFormat { format };
        }
        // 3. Responses-only model name.
        if let Some(format) = ApiFormat::from_responses_provider(model) {
            return ResolvedFormat { format };
        }
        // 4. Provider-name fallback. Unrecognized providers stay on the
        //    Anthropic path (poem's historical default base_url is
        //    `api.anthropic.com`), so custom Anthropic-compatible gateways are
        //    never silently re-routed to an OpenAI wire format.
        let provider = provider_name.trim().to_ascii_lowercase();
        let format = match ApiFormat::from_config_str(&provider) {
            Some(format) if format != ApiFormat::Auto => format,
            _ => match provider.as_str() {
                "openai" | "azure" | "foundry" | "azure-foundry" | "deepseek" | "moonshot"
                | "kimi" | "openrouter" | "qwen" | "alibaba" | "zhipu" | "glm" | "minimax"
                | "baidu" | "grok" | "xai" | "mistral" | "fireworks" | "together" | "sambanova"
                | "google" | "gemini" | "vertex" => ApiFormat::OpenAiChat,
                _ => ApiFormat::Anthropic,
            },
        };
        ResolvedFormat { format }
    }
}

/// Convert a stored canonical [`Message`] history into per-protocol input
/// elements. This is the single writer of protocol-shaped payloads; it reads
/// only canonical `ContentBlock`s so it never depends on the previous
/// provider's stream-shaped state.
pub trait ProtocolConverter {
    /// Serialize canonical messages into a protocol-agnostic input sequence.
    ///
    /// Different `ApiFormat`s interpret `Vec<serde_json::Value>` differently
    /// (OpenAI `messages` array vs Responses `input` array vs Anthropic
    /// `messages`), but they all derive from the same canonical blocks.
    fn convert_messages(&self, messages: &[Message]) -> Vec<serde_json::Value>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_prefers_explicit_anthropic() {
        let r = ResolvedFormat::detect(
            Some("anthropic"),
            "https://api.openai.com/v1/chat/completions",
            "openai",
            "gpt-4",
        );
        assert_eq!(r.format, ApiFormat::Anthropic);
    }

    #[test]
    fn detect_prefers_url_responses() {
        let r = ResolvedFormat::detect(None, "https://gw.example/v1/responses", "openai", "gpt-4");
        assert_eq!(r.format, ApiFormat::OpenAiResponses);
    }

    #[test]
    fn detect_responses_native_model() {
        let r = ResolvedFormat::detect(None, "https://api.openai.com", "openai", "gpt-5");
        assert_eq!(r.format, ApiFormat::OpenAiResponses);
        let r2 = ResolvedFormat::detect(None, "https://api.openai.com", "azure", "codex-mini");
        assert_eq!(r2.format, ApiFormat::OpenAiResponses);
    }

    #[test]
    fn detect_provider_fallback_chat() {
        let r = ResolvedFormat::detect(None, "https://api.openai.com", "deepseek", "deepseek-chat");
        assert_eq!(r.format, ApiFormat::OpenAiChat);
        let r2 = ResolvedFormat::detect(None, "https://api.anthropic.com", "anthropic", "claude");
        assert_eq!(r2.format, ApiFormat::Anthropic);
    }

    #[test]
    fn detect_responses_provider_with_auto_format_and_custom_model() {
        for provider in [
            "responses",
            "openai-responses",
            "openai_responses",
            " Responses ",
        ] {
            for explicit in [None, Some("auto"), Some("")] {
                for model in ["gpt-6.1-sol", "custom-model"] {
                    let resolved = ResolvedFormat::detect(
                        explicit,
                        "https://gateway.example/v1",
                        provider,
                        model,
                    );
                    assert_eq!(
                        resolved.format,
                        ApiFormat::OpenAiResponses,
                        "{provider} / {explicit:?} / {model}"
                    );
                }
            }
        }
        // A separately configured wire format remains authoritative.
        assert_eq!(
            ResolvedFormat::detect(
                Some("anthropic"),
                "https://gateway.example/v1",
                "responses",
                "custom-model"
            )
            .format,
            ApiFormat::Anthropic,
        );
    }

    #[test]
    fn detect_explicit_auto_falls_through_to_url() {
        let r = ResolvedFormat::detect(
            Some("auto"),
            "https://gw.example/v1/responses",
            "openai",
            "gpt-4",
        );
        assert_eq!(r.format, ApiFormat::OpenAiResponses);
        let r2 = ResolvedFormat::detect(
            Some("auto"),
            "https://gw.example/v1/chat/completions",
            "openai",
            "gpt-4",
        );
        assert_eq!(r2.format, ApiFormat::OpenAiChat);
    }

    #[test]
    fn detect_explicit_beats_url_and_model_for_anthropic_and_responses() {
        // Unambiguous `anthropic` and `responses` values always win.
        assert_eq!(
            ResolvedFormat::detect(
                Some("anthropic"),
                "https://gw.example/v1/responses",
                "openai",
                "gpt-5"
            )
            .format,
            ApiFormat::Anthropic
        );
        assert_eq!(
            ResolvedFormat::detect(
                Some("responses"),
                "https://api.anthropic.com",
                "anthropic",
                "claude"
            )
            .format,
            ApiFormat::OpenAiResponses
        );
    }

    #[test]
    fn detect_explicit_openai_respects_responses_url() {
        // The generic "openai" label must not override a precise /v1/responses URL.
        // This fixes the plan-codex config regression: `format = "openai"` with
        // `base_url = ".../v1/responses"` should hit /v1/responses, not Chat.
        let r = ResolvedFormat::detect(
            Some("openai"),
            "https://gw.example/v1/responses",
            "openai",
            "gpt-4",
        );
        assert_eq!(r.format, ApiFormat::OpenAiResponses);
        // Bare /v1 URL (no path) with explicit openai defaults to Chat.
        let r2 =
            ResolvedFormat::detect(Some("openai"), "https://api.openai.com", "openai", "gpt-4");
        assert_eq!(r2.format, ApiFormat::OpenAiChat);
    }

    #[test]
    fn responses_provider_detection() {
        assert!(ApiFormat::from_responses_provider("gpt-5").is_some());
        assert!(ApiFormat::from_responses_provider("codex-mini-latest").is_some());
        assert!(ApiFormat::from_responses_provider("o3-mini").is_some());
        assert!(ApiFormat::from_responses_provider("gpt-4o").is_none());
        assert!(ApiFormat::from_responses_provider("deepseek-chat").is_none());
    }

    #[test]
    fn format_string_roundtrip() {
        assert_eq!(
            ApiFormat::from_config_str("responses"),
            Some(ApiFormat::OpenAiResponses)
        );
        assert_eq!(
            ApiFormat::from_config_str("openai"),
            Some(ApiFormat::OpenAiChat)
        );
        assert_eq!(
            ApiFormat::from_config_str("anthropic"),
            Some(ApiFormat::Anthropic)
        );
        assert_eq!(ApiFormat::from_config_str("auto"), Some(ApiFormat::Auto));
        assert_eq!(ApiFormat::from_config_str(""), Some(ApiFormat::Auto));
        assert_eq!(
            ApiFormat::from_config_str("openai_responses"),
            Some(ApiFormat::OpenAiResponses)
        );
        assert_eq!(
            ApiFormat::from_config_str("chat"),
            Some(ApiFormat::OpenAiChat)
        );
    }
}
