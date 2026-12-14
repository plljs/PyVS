use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// GUI i18n 层消费的稳定 Tauri 错误信封。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GuiError {
    pub code: String,
    /// 用于渲染用户可见消息的翻译 key。
    #[serde(default = "default_message_key")]
    pub message_key: String,
    #[serde(default)]
    pub params: Map<String, Value>,
    pub detail: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub provider_code: Option<String>,
}

fn default_message_key() -> String {
    "legacy.backend_error".to_string()
}

/// 转换将翻译 key 存储在 params 中的旧版 payload。
fn normalize_message_key(message_key: String, params: &mut Map<String, Value>) -> String {
    if message_key != "legacy.backend_error" {
        return message_key;
    }
    params
        .remove("messageKey")
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or(message_key)
}

impl GuiError {
    pub fn with_message_key(mut self, message_key: impl Into<String>) -> Self {
        self.message_key = message_key.into();
        self
    }

    pub fn normalized(mut self) -> Self {
        self.message_key = normalize_message_key(self.message_key, &mut self.params);
        self
    }

    pub fn new(
        code: impl Into<String>,
        params: Map<String, Value>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message_key: default_message_key(),
            params,
            detail: detail.into(),
            retryable: false,
            source: None,
            provider_code: None,
        }
    }

    pub fn simple(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(code, Map::new(), detail)
    }

    /// 构造稳定代码和翻译 key 显式的错误。
    ///
    /// `simple` 仍可供旧版调用方使用，但新的表示层边界应使用此构造函数，
    /// 使 UI 无需从诊断文本推断翻译 key。
    pub fn coded(
        code: impl Into<String>,
        message_key: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self::new(code, Map::new(), detail).with_message_key(message_key)
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn provider_code(mut self, code: impl Into<String>) -> Self {
        self.provider_code = Some(code.into());
        self
    }

    pub fn param(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        if let Ok(value) = serde_json::to_value(value) {
            self.params.insert(key.into(), value);
        }
        self
    }
}

impl From<poem_voice::VoiceError> for GuiError {
    fn from(error: poem_voice::VoiceError) -> Self {
        let mut params = Map::new();
        for (key, value) in error.params() {
            params.insert(key, Value::String(value));
        }
        Self::new(error.code(), params, error.detail())
            .with_message_key(error.message_key())
            .normalized()
    }
}
impl From<String> for GuiError {
    fn from(detail: String) -> Self {
        Self::simple("legacy.backend_error", detail)
    }
}

impl From<&str> for GuiError {
    fn from(detail: &str) -> Self {
        Self::from(detail.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::GuiError;
    use poem_voice::VoiceError;
    use serde_json::{Map, Value, json};

    #[test]
    fn serde_round_trip_preserves_the_complete_error_envelope() {
        let mut params = Map::new();
        params.insert("attempt".to_string(), json!(2));
        params.insert("operation".to_string(), json!("transcribe"));
        let error = GuiError::new("voice.network", params, "upstream unavailable")
            .with_message_key("voice.errors.network")
            .retryable(true)
            .source("deepgram")
            .provider_code("DG_TIMEOUT");

        let encoded = serde_json::to_value(&error).expect("GuiError serializes");
        let decoded: GuiError = serde_json::from_value(encoded).expect("GuiError deserializes");

        assert_eq!(decoded, error);
        assert_eq!(decoded.code, "voice.network");
        assert_eq!(decoded.message_key, "voice.errors.network");
        assert_eq!(decoded.params["attempt"], json!(2));
        assert_eq!(decoded.params["operation"], json!("transcribe"));
        assert_eq!(decoded.detail, "upstream unavailable");
        assert!(decoded.retryable);
        assert_eq!(decoded.source.as_deref(), Some("deepgram"));
        assert_eq!(decoded.provider_code.as_deref(), Some("DG_TIMEOUT"));
    }

    #[test]
    fn legacy_message_key_is_taken_from_params_and_removed() {
        let legacy = json!({
            "code": "voice.network",
            "params": {
                "messageKey": "voice.errors.network",
                "attempt": 1
            },
            "detail": "offline"
        });
        let error: GuiError = serde_json::from_value(legacy).expect("legacy payload deserializes");

        let normalized = error.normalized();
        assert_eq!(normalized.message_key, "voice.errors.network");
        assert_eq!(normalized.params["attempt"], json!(1));
        assert!(!normalized.params.contains_key("messageKey"));
    }

    #[test]
    fn voice_error_conversion_keeps_stable_and_diagnostic_fields() {
        let error = GuiError::from(VoiceError::NetworkError("connection refused".to_string()));

        assert_eq!(error.code, "voice.network");
        assert_eq!(error.message_key, "voice.errors.network");
        assert_eq!(
            error.params["reason"],
            Value::String("connection refused".to_string())
        );
        assert_eq!(error.detail, "connection refused");
        assert!(!error.retryable);
        assert_eq!(error.source, None);
        assert_eq!(error.provider_code, None);
    }
}
