//! 真实 STT/TTS 提供者实现。
//!
//! 提供 Deepgram STT 和 OpenAI TTS 的具体实现，
//! 使语音功能开箱即用（配置 API 密钥后）。
//!
//! 这些提供者属于默认构建，并由 CLI 在存在对应 API key 时注入生产语音服务。

use crate::{SttProvider, SttResult, TtsProvider, TtsProviderType, TtsVoice, VoiceError};
use poem_sandbox::NetworkGuard;
use std::time::Duration;

fn voice_http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

fn check_voice_network(network_guard: Option<&NetworkGuard>, url: &str) -> Result<(), VoiceError> {
    let Some(network_guard) = network_guard else {
        return Ok(());
    };
    network_guard.check_url(url).map_err(|error| {
        VoiceError::NetworkError(format!("voice network egress blocked by Sandbox: {error}"))
    })
}

// ============================================================================
// Deepgram STT Provider
// ============================================================================

/// Deepgram STT 配置。
#[derive(Debug, Clone)]
pub struct DeepgramSttConfig {
    /// API 密钥。
    pub api_key: String,
    /// 语言（默认 en-US）。
    pub language: String,
    /// 模型（默认 nova-3）。
    pub model: String,
    /// 采样率（默认 16000）。
    pub sample_rate: u32,
}

impl Default for DeepgramSttConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            language: "en-US".to_string(),
            model: "nova-3".to_string(),
            sample_rate: 16000,
        }
    }
}

/// Deepgram STT 提供者。
///
/// 通过 HTTP API 调用 Deepgram Speech-to-Text。
/// 支持实时转录和预录制音频转录。
#[derive(Debug)]
pub struct DeepgramSttProvider {
    /// 配置。
    config: DeepgramSttConfig,
    network_guard: Option<NetworkGuard>,
    stream_buffer: Vec<i16>,
    stream_active: bool,
}

impl DeepgramSttProvider {
    /// 创建 Deepgram STT 提供者。
    pub fn new(config: DeepgramSttConfig) -> Self {
        Self {
            config,
            network_guard: None,
            stream_buffer: Vec::new(),
            stream_active: false,
        }
    }

    /// 使用 API 密钥创建默认配置的提供者。
    pub fn with_api_key(api_key: impl Into<String>) -> Self {
        Self::new(DeepgramSttConfig {
            api_key: api_key.into(),
            ..Default::default()
        })
    }

    /// 设置语音识别请求使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl SttProvider for DeepgramSttProvider {
    fn recognize(&self, audio: &[i16]) -> Result<SttResult, VoiceError> {
        if self.config.api_key.trim().is_empty() {
            return Err(VoiceError::ConfigError(
                "deepgram API key is not configured".to_string(),
            ));
        }
        if self.config.sample_rate == 0 {
            return Err(VoiceError::ConfigError(
                "deepgram sample rate must be greater than zero".to_string(),
            ));
        }
        if audio.is_empty() {
            return Err(VoiceError::AudioFormatError(
                "deepgram audio input is empty".to_string(),
            ));
        }
        // 转换 i16 音频到字节
        let audio_bytes: Vec<u8> = audio
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();

        // 构建 HTTP 请求
        let url = format!(
            "https://api.deepgram.com/v1/listen?model={}&language={}&encoding=linear16&sample_rate={}",
            self.config.model, self.config.language, self.config.sample_rate
        );
        check_voice_network(self.network_guard.as_ref(), &url)?;

        let agent = voice_http_agent();
        let response = agent
            .post(&url)
            .header("Authorization", &format!("Token {}", self.config.api_key))
            .header("Content-Type", "application/octet-stream")
            .send(&audio_bytes)
            .map_err(|e| {
                VoiceError::ProviderError(format!("deepgram: HTTP request failed: {}", e))
            })?;

        let status = response.status().as_u16();
        let mut response = response;
        let json: serde_json::Value = response.body_mut().read_json().map_err(|e| {
            VoiceError::ProviderError(format!("deepgram: JSON parse failed (HTTP {status}): {e}"))
        })?;
        if !(200..300).contains(&status) {
            return Err(VoiceError::ProviderError(format!(
                "deepgram: HTTP {status}: {}",
                json.get("err_msg")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("provider request failed")
            )));
        }

        // 解析响应
        let transcript = json
            .get("results")
            .and_then(|r| r.get("channels"))
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|ch| ch.get("alternatives"))
            .and_then(|alts| alts.as_array())
            .and_then(|arr| arr.first())
            .and_then(|alt| alt.get("transcript"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();

        let confidence = json
            .get("results")
            .and_then(|r| r.get("channels"))
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|ch| ch.get("alternatives"))
            .and_then(|alts| alts.as_array())
            .and_then(|arr| arr.first())
            .and_then(|alt| alt.get("confidence"))
            .and_then(|c| c.as_f64())
            .unwrap_or(0.0) as f32;

        if transcript.trim().is_empty() {
            return Err(VoiceError::ProviderError(
                "deepgram: response contained no transcript".to_string(),
            ));
        }

        Ok(SttResult {
            text: transcript,
            confidence,
            language: Some(self.config.language.clone()),
            is_final: true,
            duration_ms: (audio.len() as u64 * 1000) / self.config.sample_rate as u64,
        })
    }

    fn start_stream(&mut self) -> Result<(), VoiceError> {
        if self.config.api_key.trim().is_empty() {
            return Err(VoiceError::ConfigError(
                "deepgram API key is not configured".to_string(),
            ));
        }
        self.stream_buffer.clear();
        self.stream_active = true;
        Ok(())
    }

    fn push_stream_audio(&mut self, audio: &[i16]) -> Result<Option<SttResult>, VoiceError> {
        if !self.stream_active {
            return Err(VoiceError::ConfigError(
                "deepgram stream has not been started".to_string(),
            ));
        }
        self.stream_buffer.extend_from_slice(audio);
        Ok(None)
    }

    fn end_stream(&mut self) -> Result<SttResult, VoiceError> {
        if !self.stream_active {
            return Err(VoiceError::ConfigError(
                "deepgram stream has not been started".to_string(),
            ));
        }
        self.stream_active = false;
        let audio = std::mem::take(&mut self.stream_buffer);
        self.recognize(&audio)
    }

    fn name(&self) -> &str {
        "deepgram-stt"
    }
}

// ============================================================================
// OpenAI TTS Provider
// ============================================================================

/// OpenAI TTS 配置。
#[derive(Debug, Clone)]
pub struct OpenAiTtsConfig {
    /// API 密钥。
    pub api_key: String,
    /// 语音 ID（默认 alloy）。
    pub voice: String,
    /// 模型（默认 tts-1）。
    pub model: String,
}

impl Default for OpenAiTtsConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            voice: "alloy".to_string(),
            model: "tts-1".to_string(),
        }
    }
}

/// OpenAI TTS 提供者。
///
/// 通过 HTTP API 调用 OpenAI Text-to-Speech。
#[derive(Debug)]
pub struct OpenAiTtsProvider {
    /// 配置。
    config: OpenAiTtsConfig,
    network_guard: Option<NetworkGuard>,
}

impl OpenAiTtsProvider {
    /// 创建 OpenAI TTS 提供者。
    pub fn new(config: OpenAiTtsConfig) -> Self {
        Self {
            config,
            network_guard: None,
        }
    }

    /// 使用 API 密钥创建默认配置的提供者。
    pub fn with_api_key(api_key: impl Into<String>) -> Self {
        Self::new(OpenAiTtsConfig {
            api_key: api_key.into(),
            ..Default::default()
        })
    }

    /// 设置语音。
    pub fn with_voice(mut self, voice: impl Into<String>) -> Self {
        self.config.voice = voice.into();
        self
    }

    /// 设置语音合成请求使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl TtsProvider for OpenAiTtsProvider {
    fn synthesize(&self, text: &str) -> Result<Vec<i16>, VoiceError> {
        if self.config.api_key.trim().is_empty() {
            return Err(VoiceError::ConfigError(
                "openai API key is not configured".to_string(),
            ));
        }
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }

        let url = "https://api.openai.com/v1/audio/speech";
        check_voice_network(self.network_guard.as_ref(), url)?;

        let body = serde_json::json!({
            "model": self.config.model,
            "input": text,
            "voice": self.config.voice,
            "response_format": "pcm",  // 16-bit PCM at 24kHz
        });

        let agent = voice_http_agent();
        let response = agent
            .post(url)
            .header("Authorization", &format!("Bearer {}", self.config.api_key))
            .header("Content-Type", "application/json")
            .send_json(&body)
            .map_err(|e| {
                VoiceError::ProviderError(format!("openai-tts: HTTP request failed: {}", e))
            })?;
        let status = response.status().as_u16();
        let mut response = response;

        // 读取 PCM 音频数据
        let audio_bytes = response.body_mut().read_to_vec().map_err(|e| {
            VoiceError::ProviderError(format!(
                "openai-tts: Read response failed (HTTP {status}): {e}"
            ))
        })?;
        if !(200..300).contains(&status) {
            return Err(VoiceError::ProviderError(format!(
                "openai-tts: HTTP {status}: provider request failed"
            )));
        }
        if audio_bytes.is_empty() {
            return Err(VoiceError::ProviderError(
                "openai-tts: provider returned empty audio".to_string(),
            ));
        }
        if audio_bytes.len() % 2 != 0 {
            return Err(VoiceError::AudioFormatError(
                "openai-tts: PCM response has an odd byte length".to_string(),
            ));
        }
        let audio_samples: Vec<i16> = audio_bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        Ok(audio_samples)
    }

    fn synthesize_stream(&self, text: &str) -> Result<Vec<Vec<i16>>, VoiceError> {
        Ok(chunk_pcm(self.synthesize(text)?, 4096))
    }

    fn voices(&self) -> Vec<TtsVoice> {
        // OpenAI 提供的语音列表
        vec![
            TtsVoice {
                id: "alloy".to_string(),
                name: "Alloy".to_string(),
                language: "en-US".to_string(),
                gender: Some("neutral".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
            TtsVoice {
                id: "echo".to_string(),
                name: "Echo".to_string(),
                language: "en-US".to_string(),
                gender: Some("male".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
            TtsVoice {
                id: "fable".to_string(),
                name: "Fable".to_string(),
                language: "en-US".to_string(),
                gender: Some("neutral".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
            TtsVoice {
                id: "onyx".to_string(),
                name: "Onyx".to_string(),
                language: "en-US".to_string(),
                gender: Some("male".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
            TtsVoice {
                id: "nova".to_string(),
                name: "Nova".to_string(),
                language: "en-US".to_string(),
                gender: Some("female".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
            TtsVoice {
                id: "shimmer".to_string(),
                name: "Shimmer".to_string(),
                language: "en-US".to_string(),
                gender: Some("female".to_string()),
                provider: TtsProviderType::OpenAiTts,
            },
        ]
    }

    fn name(&self) -> &str {
        "openai-tts"
    }
}

fn chunk_pcm(audio: Vec<i16>, chunk_samples: usize) -> Vec<Vec<i16>> {
    audio
        .chunks(chunk_samples.max(1))
        .map(<[i16]>::to_vec)
        .collect()
}

// ============================================================================
// 测试用 Fake Provider（已在 lib.rs 中，这里仅为兼容）
// ============================================================================

/// 测试用 Fake STT Provider。
#[derive(Debug)]
#[cfg(test)]
pub struct FakeSttProvider {
    name: String,
}

#[cfg(test)]
impl FakeSttProvider {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

#[cfg(test)]
impl SttProvider for FakeSttProvider {
    fn recognize(&self, _audio: &[i16]) -> Result<SttResult, VoiceError> {
        Ok(SttResult {
            text: "fake transcript".to_string(),
            confidence: 1.0,
            language: Some("en-US".to_string()),
            is_final: true,
            duration_ms: 0,
        })
    }

    fn start_stream(&mut self) -> Result<(), VoiceError> {
        Ok(())
    }

    fn push_stream_audio(&mut self, _audio: &[i16]) -> Result<Option<SttResult>, VoiceError> {
        Ok(None)
    }

    fn end_stream(&mut self) -> Result<SttResult, VoiceError> {
        Ok(SttResult {
            text: "fake stream result".to_string(),
            confidence: 1.0,
            language: Some("en-US".to_string()),
            is_final: true,
            duration_ms: 0,
        })
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// 测试用 Fake TTS Provider。
#[derive(Debug)]
#[cfg(test)]
pub struct FakeTtsProvider;

#[cfg(test)]
impl TtsProvider for FakeTtsProvider {
    fn synthesize(&self, _text: &str) -> Result<Vec<i16>, VoiceError> {
        // 返回 1 秒静音（16000 样本）
        Ok(vec![0i16; 16000])
    }

    fn synthesize_stream(&self, text: &str) -> Result<Vec<Vec<i16>>, VoiceError> {
        Ok(vec![self.synthesize(text)?])
    }

    fn voices(&self) -> Vec<TtsVoice> {
        vec![TtsVoice {
            id: "fake".to_string(),
            name: "Fake Voice".to_string(),
            language: "en-US".to_string(),
            gender: None,
            provider: TtsProviderType::Custom("fake".to_string()),
        }]
    }

    fn name(&self) -> &str {
        "fake-tts"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepgram_stt_provider_has_correct_name() {
        let provider = DeepgramSttProvider::with_api_key("test-key");
        assert_eq!(provider.name(), "deepgram-stt");
    }

    #[test]
    fn openai_tts_provider_has_correct_name() {
        let provider = OpenAiTtsProvider::with_api_key("test-key");
        assert_eq!(provider.name(), "openai-tts");
    }

    #[test]
    fn openai_tts_provider_returns_voice_list() {
        let provider = OpenAiTtsProvider::with_api_key("test-key");
        let voices = provider.voices();
        assert!(!voices.is_empty());
        assert!(voices.iter().any(|v| v.id == "alloy"));
    }

    #[test]
    fn deepgram_stt_obeys_network_guard_before_request() {
        let provider = DeepgramSttProvider::with_api_key("test-key").with_network_guard(
            NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll).with_enforcement(true),
        );
        let error = provider.recognize(&[0i16; 16]).unwrap_err();
        assert!(
            matches!(error, VoiceError::NetworkError(ref reason) if reason.contains("Sandbox") && reason.contains("denies all network access"))
        );
    }

    #[test]
    fn openai_tts_obeys_network_guard_before_request() {
        let provider = OpenAiTtsProvider::with_api_key("test-key").with_network_guard(
            NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll).with_enforcement(true),
        );
        let error = provider.synthesize("hello").unwrap_err();
        assert!(
            matches!(error, VoiceError::NetworkError(ref reason) if reason.contains("Sandbox") && reason.contains("denies all network access"))
        );
    }

    #[test]
    fn fake_stt_provider_returns_fake_result() {
        let provider = FakeSttProvider::new("test-fake");
        let result = provider.recognize(&[0i16; 1000]).unwrap();
        assert_eq!(result.text, "fake transcript");
    }

    #[test]
    fn fake_tts_provider_returns_silence() {
        let provider = FakeTtsProvider;
        let audio = provider.synthesize("test").unwrap();
        assert!(audio.iter().all(|s| *s == 0));
    }

    #[test]
    fn deepgram_buffered_stream_requires_start_and_rejects_empty_final_audio() {
        let mut provider = DeepgramSttProvider::with_api_key("test-key");
        assert!(provider.push_stream_audio(&[1, 2]).is_err());
        provider.start_stream().unwrap();
        assert!(provider.push_stream_audio(&[]).unwrap().is_none());
        assert!(matches!(
            provider.end_stream(),
            Err(VoiceError::AudioFormatError(_))
        ));
    }

    #[test]
    fn pcm_stream_chunking_is_stable_and_lossless() {
        let audio = (0..10).collect::<Vec<i16>>();
        let chunks = chunk_pcm(audio.clone(), 4);
        assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4, 2]);
        assert_eq!(chunks.concat(), audio);
    }
}
