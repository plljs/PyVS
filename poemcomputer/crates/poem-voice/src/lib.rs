//! PoemAI 语音模式。
//!
//! 提供语音模式、关键词检测、语音命令处理和音频缓冲区管理。
//!
//! 对齐 TS `src/services/voice.ts`、`src/services/voiceStreamSTT.ts`、
//! `src/services/voiceKeyterms.ts`，包括：
//! - 语音模式与配置
//! - 语音命令映射
//! - 关键词检测
//! - 音频环形缓冲区
//! - STT/TTS 提供者抽象
//! - 流式语音识别
//! - 语音服务生命周期
//!
//! # 提供者实现
//!
//! 使用 `providers` 模块中的 `DeepgramSttProvider` 和 `OpenAiTtsProvider`：
//!
//! ```ignore
//! use poem_voice::{VoiceService, providers::{DeepgramSttProvider, OpenAiTtsProvider}};
//!
//! let stt = DeepgramSttProvider::with_api_key("your-deepgram-key");
//! let tts = OpenAiTtsProvider::with_api_key("your-openai-key");
//! let service = VoiceService::with_providers(config, Box::new(stt), Box::new(tts));
//! ```

pub mod providers;

// 重导出具体 STT/TTS 提供者，使调用方（如 poem-cli）可按需实例化真实 provider，
// 避免"提供者实现存在但从未被接入"的整合缺失。
pub use providers::{DeepgramSttConfig, DeepgramSttProvider, OpenAiTtsConfig, OpenAiTtsProvider};
#[cfg(test)]
pub use providers::{FakeSttProvider, FakeTtsProvider};

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use poem_i18n::{t, t_with_params};

/// 语音模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceMode {
    Off,
    SttOnly,
    TtsOnly,
    FullDuplex,
}

impl VoiceMode {
    /// 转换到下一个模式。
    pub fn next(self) -> Self {
        match self {
            VoiceMode::Off => VoiceMode::SttOnly,
            VoiceMode::SttOnly => VoiceMode::TtsOnly,
            VoiceMode::TtsOnly => VoiceMode::FullDuplex,
            VoiceMode::FullDuplex => VoiceMode::Off,
        }
    }

    /// 是否支持录音。
    pub fn supports_recording(self) -> bool {
        matches!(self, VoiceMode::SttOnly | VoiceMode::FullDuplex)
    }

    /// 是否支持播放。
    pub fn supports_playback(self) -> bool {
        matches!(self, VoiceMode::TtsOnly | VoiceMode::FullDuplex)
    }
}

/// 语音配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceConfig {
    pub mode: VoiceMode,
    pub stt_language: String,
    pub tts_voice: String,
    pub sample_rate: u32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            mode: VoiceMode::Off,
            stt_language: "en-US".to_string(),
            tts_voice: "alloy".to_string(),
            sample_rate: 16000,
        }
    }
}

/// 语音命令映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCommand {
    pub spoken: String,
    pub command: String,
    pub description: String,
}

/// 默认语音命令。
pub fn default_voice_commands() -> Vec<VoiceCommand> {
    vec![
        VoiceCommand {
            spoken: "help".into(),
            command: "/help".into(),
            description: "Show help".into(),
        },
        VoiceCommand {
            spoken: "clear".into(),
            command: "/clear".into(),
            description: "Clear screen".into(),
        },
        VoiceCommand {
            spoken: "undo".into(),
            command: "/undo".into(),
            description: "Undo last change".into(),
        },
        VoiceCommand {
            spoken: "commit".into(),
            command: "/commit".into(),
            description: "Create commit".into(),
        },
        VoiceCommand {
            spoken: "test".into(),
            command: "/test".into(),
            description: "Run tests".into(),
        },
        VoiceCommand {
            spoken: "status".into(),
            command: "/status".into(),
            description: "Show status".into(),
        },
        VoiceCommand {
            spoken: "config".into(),
            command: "/config".into(),
            description: "Show config".into(),
        },
        VoiceCommand {
            spoken: "quit".into(),
            command: "/quit".into(),
            description: "Exit".into(),
        },
        VoiceCommand {
            spoken: "voice off".into(),
            command: "/voice off".into(),
            description: "Disable voice".into(),
        },
    ]
}

/// 解析语音输入为命令。
pub fn parse_voice_command(input: &str, commands: &[VoiceCommand]) -> Option<String> {
    let lower = input.trim().to_ascii_lowercase();
    for cmd in commands {
        if lower == cmd.spoken || lower.starts_with(&format!("{} ", cmd.spoken)) {
            return Some(cmd.command.clone());
        }
    }
    // 检查是否直接说了 slash 命令
    if lower.starts_with('/') {
        return Some(input.trim().to_string());
    }
    None
}

/// 语音关键词（带置信度）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceKeyword {
    pub keyword: String,
    pub sensitivity: f32,
}

/// 关键词检测结果。
#[derive(Debug, Clone)]
pub struct DetectionResult {
    pub keyword: String,
    pub confidence: f32,
}

/// 语音关键词检测器。
#[derive(Debug)]
pub struct VoiceKeywordDetector {
    keywords: Vec<VoiceKeyword>,
}

impl VoiceKeywordDetector {
    pub fn new(keywords: Vec<VoiceKeyword>) -> Self {
        Self { keywords }
    }

    /// 检测关键词（返回置信度最高的匹配）。
    pub fn detect(&self, text: &str) -> Option<DetectionResult> {
        let lower = text.to_ascii_lowercase();
        self.keywords
            .iter()
            .filter(|k| lower.contains(&k.keyword.to_ascii_lowercase()))
            .map(|k| DetectionResult {
                keyword: k.keyword.clone(),
                confidence: k.sensitivity,
            })
            .max_by(|a, b| {
                a.confidence
                    .partial_cmp(&b.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// 检测所有匹配的关键词。
    pub fn detect_all(&self, text: &str) -> Vec<DetectionResult> {
        let lower = text.to_ascii_lowercase();
        self.keywords
            .iter()
            .filter(|k| lower.contains(&k.keyword.to_ascii_lowercase()))
            .map(|k| DetectionResult {
                keyword: k.keyword.clone(),
                confidence: k.sensitivity,
            })
            .collect()
    }
}

/// 音频环形缓冲区。
#[derive(Debug)]
pub struct AudioRingBuffer {
    buffer: VecDeque<i16>,
    capacity: usize,
}

impl AudioRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// 写入采样数据。零容量缓冲区明确丢弃输入，保持容量不变。
    pub fn write(&mut self, samples: &[i16]) {
        if self.capacity == 0 {
            return;
        }
        for &sample in samples {
            if self.buffer.len() >= self.capacity {
                self.buffer.pop_front();
            }
            self.buffer.push_back(sample);
        }
    }

    /// 读取所有采样数据。
    pub fn read(&self) -> Vec<i16> {
        self.buffer.iter().copied().collect()
    }

    /// 清空缓冲区。
    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    /// 当前长度。
    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// 是否已满。
    pub fn is_full(&self) -> bool {
        self.buffer.len() >= self.capacity
    }
}

/// 语音服务。
#[derive(Debug)]
pub struct VoiceService {
    /// 当前语音配置。
    config: VoiceConfig,
    /// 是否正在录音。
    is_recording: bool,
    /// 是否正在播放。
    is_playing: bool,
    /// 录音缓冲区。
    audio_buffer: AudioRingBuffer,
    /// 语音命令映射表。
    commands: Vec<VoiceCommand>,
    /// 可注入 STT 提供者。
    ///
    /// 默认为空，表示当前环境尚未完成真实语音识别配置；核心路径必须返回结构化错误，
    /// 不能把未配置 provider 的情况伪装成识别成功。
    stt_provider: Option<Box<dyn SttProvider>>,
    /// 可注入 TTS 提供者。
    ///
    /// 默认为空，表示当前环境尚未完成真实语音合成配置；测试和离线验收通过 fake provider
    /// 驱动完整链路，生产环境应注入真实 provider。
    tts_provider: Option<Box<dyn TtsProvider>>,
    /// 最近一次 STT 识别结果。
    last_stt_result: Option<SttResult>,
    /// 最近一次 TTS 合成出的播放音频。
    playback_buffer: Vec<i16>,
}

impl VoiceService {
    /// 创建未配置 provider 的语音服务。
    ///
    /// `config` 是运行时语音配置；返回值只启用模式、录音缓冲区和命令解析能力。
    /// 该函数不访问麦克风、不启动网络请求，也不会伪造 STT/TTS provider。
    pub fn new(config: VoiceConfig) -> Self {
        Self {
            config,
            is_recording: false,
            is_playing: false,
            audio_buffer: AudioRingBuffer::new(16000 * 30), // 30 seconds at 16kHz
            commands: default_voice_commands(),
            stt_provider: None,
            tts_provider: None,
            last_stt_result: None,
            playback_buffer: Vec::new(),
        }
    }

    /// 创建带 STT provider 的语音服务。
    ///
    /// `config` 是运行时语音配置；`provider` 是调用方已经完成鉴权和端点配置的识别后端。
    /// 返回值可直接执行录音识别链路；函数本身不发起识别请求。
    pub fn with_stt_provider(config: VoiceConfig, provider: Box<dyn SttProvider>) -> Self {
        let mut service = Self::new(config);
        service.stt_provider = Some(provider);
        service
    }

    /// 创建带 STT 和 TTS provider 的语音服务。
    ///
    /// `config` 是运行时语音配置；`stt_provider` 和 `tts_provider` 分别提供识别与合成能力。
    /// 返回值支持完整的录音、识别、命令解析和播放链路。
    pub fn with_providers(
        config: VoiceConfig,
        stt_provider: Box<dyn SttProvider>,
        tts_provider: Box<dyn TtsProvider>,
    ) -> Self {
        let mut service = Self::new(config);
        service.stt_provider = Some(stt_provider);
        service.tts_provider = Some(tts_provider);
        service
    }

    /// 注入或替换 STT provider。
    ///
    /// `provider` 是新的识别后端；该函数只更新内存状态，不清空录音缓冲区。
    pub fn set_stt_provider(&mut self, provider: Box<dyn SttProvider>) {
        self.stt_provider = Some(provider);
    }

    /// 注入或替换 TTS provider。
    ///
    /// `provider` 是新的合成后端；该函数只更新内存状态，不开始播放。
    pub fn set_tts_provider(&mut self, provider: Box<dyn TtsProvider>) {
        self.tts_provider = Some(provider);
    }

    pub fn config(&self) -> &VoiceConfig {
        &self.config
    }

    /// 是否已经注入 STT provider。
    pub fn has_stt_provider(&self) -> bool {
        self.stt_provider.is_some()
    }

    /// 是否已经注入 TTS provider。
    pub fn has_tts_provider(&self) -> bool {
        self.tts_provider.is_some()
    }

    /// 返回当前语音命令映射。
    ///
    /// 返回克隆值，避免调用方修改内部命令表后绕过 `add_command` 的边界。
    pub fn commands(&self) -> Vec<VoiceCommand> {
        self.commands.clone()
    }

    pub fn is_enabled(&self) -> bool {
        self.config.mode != VoiceMode::Off
    }

    /// 返回当前运行时审计快照。
    ///
    /// 该快照只反映内存服务、provider 注入和缓冲区状态，不探测麦克风、扬声器或网络 STT/TTS。
    pub fn runtime_audit(&self) -> VoiceRuntimeAudit {
        let mut unmet_requirements = Vec::new();
        if self.config.mode.supports_recording() && self.stt_provider.is_none() {
            unmet_requirements.push("stt_provider".to_string());
        }
        if self.config.mode.supports_playback() && self.tts_provider.is_none() {
            unmet_requirements.push("tts_provider".to_string());
        }
        VoiceRuntimeAudit {
            mode: self.config.mode,
            enabled: self.is_enabled(),
            recording_supported: self.config.mode.supports_recording(),
            playback_supported: self.config.mode.supports_playback(),
            is_recording: self.is_recording,
            is_playing: self.is_playing,
            stt_provider_configured: self.stt_provider.is_some(),
            tts_provider_configured: self.tts_provider.is_some(),
            recorded_sample_count: self.audio_buffer.len(),
            last_stt_text: self
                .last_stt_result
                .as_ref()
                .map(|result| result.text.clone()),
            playback_sample_count: self.playback_buffer.len(),
            unmet_requirements,
        }
    }

    /// 设置模式。
    pub fn set_mode(&mut self, mode: VoiceMode) {
        self.config.mode = mode;
        if !mode.supports_recording() {
            self.is_recording = false;
        }
        if !mode.supports_playback() {
            self.is_playing = false;
        }
    }

    /// 切换到下一个模式。
    pub fn cycle_mode(&mut self) {
        self.set_mode(self.config.mode.next());
    }

    pub fn start_recording(&mut self) -> bool {
        if !self.config.mode.supports_recording() {
            return false;
        }
        self.is_recording = true;
        self.audio_buffer.clear();
        true
    }

    pub fn stop_recording(&mut self) {
        self.is_recording = false;
    }

    pub fn is_recording(&self) -> bool {
        self.is_recording
    }

    /// 写入音频数据到缓冲区。
    pub fn write_audio(&mut self, samples: &[i16]) {
        if self.is_recording {
            self.audio_buffer.write(samples);
        }
    }

    /// 获取录制的音频数据。
    pub fn get_recorded_audio(&self) -> Vec<i16> {
        self.audio_buffer.read()
    }

    /// 识别当前录音缓冲区。
    ///
    /// 返回 provider 的最终或中间识别结果；如果当前模式不支持录音、没有录音数据或没有配置
    /// STT provider，则返回明确错误。成功后会保存最近一次识别结果，便于 UI 展示状态。
    pub fn recognize_recorded_audio(&mut self) -> Result<SttResult, VoiceError> {
        if !self.config.mode.supports_recording() {
            return Err(VoiceError::Unsupported(t("voice.modeNotSupportRecording")));
        }
        let audio = self.audio_buffer.read();
        if audio.is_empty() {
            return Err(VoiceError::AudioFormatError(t(
                "voice.recordingBufferEmpty",
            )));
        }
        let provider = self
            .stt_provider
            .as_ref()
            .ok_or_else(|| VoiceError::Unsupported(t("voice.sttProviderNotConfigured")))?;
        let result = provider.recognize(&audio)?;
        self.last_stt_result = Some(result.clone());
        Ok(result)
    }

    /// 识别录音并解析为斜杠命令。
    ///
    /// 返回值包含 STT 结果和可选命令；没有匹配命令时仍返回成功识别结果。
    /// 错误语义与 `recognize_recorded_audio` 保持一致。
    pub fn recognize_recorded_command(&mut self) -> Result<VoiceRecognition, VoiceError> {
        let result = self.recognize_recorded_audio()?;
        let command = self.process_voice_input(&result.text);
        Ok(VoiceRecognition { result, command })
    }

    pub fn start_playing(&mut self) -> bool {
        if !self.config.mode.supports_playback() {
            return false;
        }
        self.is_playing = true;
        true
    }

    pub fn stop_playing(&mut self) {
        self.is_playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// 合成文本并进入播放状态。
    ///
    /// `text` 是需要朗读的文本；函数会调用已配置的 TTS provider 合成 PCM 样本并写入播放缓冲区。
    /// 如果当前模式不支持播放、文本为空或未配置 provider，则返回结构化错误。
    pub fn speak_text(&mut self, text: &str) -> Result<TtsPlayback, VoiceError> {
        if !self.config.mode.supports_playback() {
            return Err(VoiceError::Unsupported(t("voice.modeNotSupportPlayback")));
        }
        if text.trim().is_empty() {
            return Err(VoiceError::ConfigError(t("voice.ttsTextEmpty")));
        }
        let provider = self
            .tts_provider
            .as_ref()
            .ok_or_else(|| VoiceError::Unsupported(t("voice.ttsProviderNotConfigured")))?;
        let audio = provider.synthesize(text)?;
        self.playback_buffer = audio.clone();
        self.is_playing = true;
        Ok(TtsPlayback {
            provider: provider.name().to_string(),
            sample_count: audio.len(),
            audio,
        })
    }

    /// 返回最近一次合成的播放音频。
    ///
    /// 返回值是当前播放缓冲区的拷贝，用于测试、UI 波形或后续平台音频设备适配。
    /// 该函数不修改播放状态，也不访问音频硬件。
    pub fn playback_audio(&self) -> Vec<i16> {
        self.playback_buffer.clone()
    }

    /// 返回最近一次 STT 识别结果。
    ///
    /// 返回值为只读引用；没有成功识别过时返回 `None`。
    pub fn last_stt_result(&self) -> Option<&SttResult> {
        self.last_stt_result.as_ref()
    }

    /// 处理语音输入（尝试匹配命令）。
    pub fn process_voice_input(&self, text: &str) -> Option<String> {
        parse_voice_command(text, &self.commands)
    }

    /// 添加自定义语音命令。
    pub fn add_command(&mut self, cmd: VoiceCommand) {
        self.commands.push(cmd);
    }
}

/// 语音识别后的命令解析结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceRecognition {
    /// 原始 STT 识别结果。
    pub result: SttResult,
    /// 从识别文本映射出的斜杠命令。
    ///
    /// 没有匹配默认或自定义语音命令时为 `None`，调用方可以把识别文本当作普通输入。
    pub command: Option<String>,
}

/// TTS 播放准备结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsPlayback {
    /// 执行合成的 provider 名称。
    pub provider: String,
    /// 合成出的样本数量。
    pub sample_count: usize,
    /// 合成出的 PCM16 音频样本。
    pub audio: Vec<i16>,
}

/// 语音运行时审计快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRuntimeAudit {
    /// 当前语音模式。
    pub mode: VoiceMode,
    /// 服务是否启用。
    pub enabled: bool,
    /// 当前模式是否支持录音。
    pub recording_supported: bool,
    /// 当前模式是否支持播放。
    pub playback_supported: bool,
    /// 是否正在录音。
    pub is_recording: bool,
    /// 是否正在播放。
    pub is_playing: bool,
    /// 是否已配置 STT provider。
    pub stt_provider_configured: bool,
    /// 是否已配置 TTS provider。
    pub tts_provider_configured: bool,
    /// 当前录音缓冲区样本数。
    pub recorded_sample_count: usize,
    /// 最近一次 STT 文本。
    pub last_stt_text: Option<String>,
    /// 当前播放缓冲区样本数。
    pub playback_sample_count: usize,
    /// 当前模式仍缺少的运行时依赖。
    pub unmet_requirements: Vec<String>,
}

impl VoiceRuntimeAudit {
    /// 当前模式的 provider 依赖是否已满足。
    pub fn provider_ready(&self) -> bool {
        self.unmet_requirements.is_empty()
    }
}

/// 离线语音烟测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceOfflineSmokeResult {
    /// 烟测使用的模式。
    pub mode: VoiceMode,
    /// 录入的样本数。
    pub recorded_sample_count: usize,
    /// fake STT provider 返回的文本。
    pub recognized_text: String,
    /// 解析出的斜杠命令。
    pub parsed_command: Option<String>,
    /// fake TTS provider 名称。
    pub tts_provider: String,
    /// fake TTS 合成样本数。
    pub playback_sample_count: usize,
    /// 烟测后的运行时审计快照。
    pub audit: VoiceRuntimeAudit,
}

/// 运行不访问真实硬件和网络的语音链路烟测。
///
/// 该函数使用显式命名的 fake provider，验证录音缓冲区、STT、命令解析、TTS 和播放缓冲区
/// 在 Rust 服务层能够连通。它不代表真实麦克风、系统音频设备或云端 provider 已验收。
pub fn run_offline_voice_smoke() -> Result<VoiceOfflineSmokeResult, VoiceError> {
    let config = VoiceConfig {
        mode: VoiceMode::FullDuplex,
        ..VoiceConfig::default()
    };
    let mut service = VoiceService::with_providers(
        config,
        Box::new(FakeOfflineSttProvider::new("status")),
        Box::new(FakeOfflineTtsProvider),
    );
    if !service.start_recording() {
        return Err(VoiceError::Unsupported(t(
            "voice.offlineSmokeRecordingFailed",
        )));
    }
    service.write_audio(&[100, 200, 300, 400]);
    service.stop_recording();

    let recognition = service.recognize_recorded_command()?;
    let playback = service.speak_text(&recognition.result.text)?;
    let audit = service.runtime_audit();

    Ok(VoiceOfflineSmokeResult {
        mode: service.config().mode,
        recorded_sample_count: audit.recorded_sample_count,
        recognized_text: recognition.result.text,
        parsed_command: recognition.command,
        tts_provider: playback.provider,
        playback_sample_count: playback.sample_count,
        audit,
    })
}

/// 离线烟测 STT fake provider。
#[derive(Debug)]
struct FakeOfflineSttProvider {
    text: String,
}

impl FakeOfflineSttProvider {
    /// 创建固定文本 fake provider。
    fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// 构造识别结果。
    fn result(&self, audio: &[i16], is_final: bool) -> SttResult {
        SttResult {
            text: self.text.clone(),
            confidence: 1.0,
            language: Some("en-US".to_string()),
            is_final,
            duration_ms: audio.len() as u64,
        }
    }
}

impl SttProvider for FakeOfflineSttProvider {
    fn recognize(&self, audio: &[i16]) -> Result<SttResult, VoiceError> {
        if audio.is_empty() {
            return Err(VoiceError::AudioFormatError(t("voice.fakeSttEmptyAudio")));
        }
        Ok(self.result(audio, true))
    }

    fn start_stream(&mut self) -> Result<(), VoiceError> {
        Ok(())
    }

    fn push_stream_audio(&mut self, audio: &[i16]) -> Result<Option<SttResult>, VoiceError> {
        Ok(Some(self.result(audio, false)))
    }

    fn end_stream(&mut self) -> Result<SttResult, VoiceError> {
        Ok(self.result(&[1], true))
    }

    fn name(&self) -> &str {
        "fake-offline-stt"
    }
}

/// 离线烟测 TTS fake provider。
#[derive(Debug)]
struct FakeOfflineTtsProvider;

impl TtsProvider for FakeOfflineTtsProvider {
    fn synthesize(&self, text: &str) -> Result<Vec<i16>, VoiceError> {
        if text.trim().is_empty() {
            return Err(VoiceError::ConfigError(t("voice.fakeTtsEmptyText")));
        }
        Ok(text.bytes().map(i16::from).collect())
    }

    fn synthesize_stream(&self, text: &str) -> Result<Vec<Vec<i16>>, VoiceError> {
        Ok(vec![self.synthesize(text)?])
    }

    fn voices(&self) -> Vec<TtsVoice> {
        vec![TtsVoice {
            id: "fake-offline".to_string(),
            name: "Fake Offline Voice".to_string(),
            language: "en-US".to_string(),
            gender: None,
            provider: TtsProviderType::Local,
        }]
    }

    fn name(&self) -> &str {
        "fake-offline-tts"
    }
}

// ============================================================================
// STT 提供者抽象（对齐 TS services/voiceStreamSTT.ts）
// ============================================================================

/// STT 提供者类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SttProviderType {
    /// OpenAI Whisper。
    Whisper,
    /// Google Speech-to-Text。
    GoogleStt,
    /// Azure Speech。
    AzureStt,
    /// 本地引擎。
    Local,
    /// 自定义。
    Custom(String),
}

/// STT 识别结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttResult {
    /// 识别文本。
    pub text: String,
    /// 置信度 (0.0 - 1.0)。
    pub confidence: f32,
    /// 语言。
    pub language: Option<String>,
    /// 是否为最终结果。
    pub is_final: bool,
    /// 执行时间（毫秒）。
    pub duration_ms: u64,
}

/// STT 提供者配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttConfig {
    /// 提供者类型。
    pub provider: SttProviderType,
    /// API 密钥。
    pub api_key: Option<String>,
    /// API 端点。
    pub endpoint: Option<String>,
    /// 语言。
    pub language: String,
    /// 是否启用流式识别。
    pub streaming: bool,
    /// 采样率。
    pub sample_rate: u32,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self {
            provider: SttProviderType::Whisper,
            api_key: None,
            endpoint: None,
            language: "en-US".to_string(),
            streaming: false,
            sample_rate: 16000,
        }
    }
}

/// STT 提供者 trait。
pub trait SttProvider: std::fmt::Debug {
    /// 识别音频数据。
    fn recognize(&self, audio: &[i16]) -> Result<SttResult, VoiceError>;

    /// 开始流式识别。
    fn start_stream(&mut self) -> Result<(), VoiceError>;

    /// 推送流式音频数据。
    fn push_stream_audio(&mut self, audio: &[i16]) -> Result<Option<SttResult>, VoiceError>;

    /// 结束流式识别。
    fn end_stream(&mut self) -> Result<SttResult, VoiceError>;

    /// 提供者名称。
    fn name(&self) -> &str;
}

// ============================================================================
// TTS 提供者抽象（对齐 TS services/voice.ts）
// ============================================================================

/// TTS 提供者类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TtsProviderType {
    /// OpenAI TTS。
    OpenAiTts,
    /// Google Text-to-Speech。
    GoogleTts,
    /// Azure Speech。
    AzureTts,
    /// 本地引擎。
    Local,
    /// 自定义。
    Custom(String),
}

/// TTS 语音。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsVoice {
    /// 语音 ID。
    pub id: String,
    /// 语音名称。
    pub name: String,
    /// 语言。
    pub language: String,
    /// 性别。
    pub gender: Option<String>,
    /// 提供者。
    pub provider: TtsProviderType,
}

/// TTS 提供者配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsConfig {
    /// 提供者类型。
    pub provider: TtsProviderType,
    /// API 密钥。
    pub api_key: Option<String>,
    /// API 端点。
    pub endpoint: Option<String>,
    /// 语音 ID。
    pub voice_id: String,
    /// 语速 (0.25 - 4.0)。
    pub speed: f32,
    /// 输出格式。
    pub format: AudioFormat,
}

/// 音频格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioFormat {
    /// PCM 16-bit。
    Pcm16,
    /// MP3。
    Mp3,
    /// WAV。
    Wav,
    /// OGG。
    Ogg,
    /// FLAC。
    Flac,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            provider: TtsProviderType::OpenAiTts,
            api_key: None,
            endpoint: None,
            voice_id: "alloy".to_string(),
            speed: 1.0,
            format: AudioFormat::Pcm16,
        }
    }
}

/// TTS 提供者 trait。
pub trait TtsProvider: std::fmt::Debug {
    /// 合成语音。
    fn synthesize(&self, text: &str) -> Result<Vec<i16>, VoiceError>;

    /// 流式合成（返回音频块迭代器）。
    fn synthesize_stream(&self, text: &str) -> Result<Vec<Vec<i16>>, VoiceError>;

    /// 获取可用语音列表。
    fn voices(&self) -> Vec<TtsVoice>;

    /// 提供者名称。
    fn name(&self) -> &str;
}

// ============================================================================
// 真实语音外部 E2E 证据
// ============================================================================

/// 真实 STT/TTS roundtrip 外部证据校验报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealRoundtripEvidenceReport {
    /// 场景名称。
    pub scenario: String,
    /// 真实运行 ID。
    pub run_id: String,
    /// 运行平台。
    pub platform: String,
    /// STT provider 名称。
    pub stt_provider_name: String,
    /// TTS provider 名称。
    pub tts_provider_name: String,
    /// 录音或输入音频样本数。
    pub input_sample_count: u64,
    /// 合成输出音频样本或字节数。
    pub tts_audio_sample_count: u64,
    /// 外部输出校验方式。
    pub audio_output_probe: String,
}

/// 真实 STT/TTS roundtrip 外部执行器输入。
///
/// 该结构承载外部环境已经完成的真实观测结果：Rust 侧只负责证据归一化和校验，
/// 不把离线 provider、模板或缺失硬件/API 的状态转换成通过证据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealRoundtripEvidenceInput {
    pub run_id: String,
    pub platform: String,
    pub rust_binary_sha256: String,
    pub provider_injection_trace: String,
    pub audio_input_device: String,
    pub audio_input_sample_count: u64,
    pub stt_provider_name: String,
    pub recognized_text: String,
    pub stt_duration_ms: u64,
    pub tts_provider_name: String,
    pub tts_provider_injection_trace: String,
    pub tts_audio_sample_count: u64,
    pub audio_output_device: String,
    pub audio_output_probe: String,
    pub diagnostics: String,
}

/// 真实语音输入观测。
///
/// 该结构对应旧版 `services/voice.ts` 的真实录音入口：native audio、arecord、SoX 或
/// 外部音频 fixture runner 必须实际产出 16kHz mono PCM 或等价可审计样本数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealAudioInputObservation {
    pub device: String,
    pub sample_count: u64,
    pub diagnostics: String,
}

/// 真实 STT provider 观测。
///
/// 该结构对应旧版 `services/voiceStreamSTT.ts` 的 voice_stream/Deepgram 类真实识别结果。
/// `provider_injection_trace` 必须能证明 Rust runtime 已注入真实 provider。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealSttObservation {
    pub provider_name: String,
    pub provider_injection_trace: String,
    pub recognized_text: String,
    pub duration_ms: u64,
    pub diagnostics: String,
}

/// 真实 TTS provider 观测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealTtsObservation {
    pub provider_name: String,
    pub provider_injection_trace: String,
    pub audio_sample_count: u64,
    pub diagnostics: String,
}

/// 真实音频输出或 loopback 观测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealAudioOutputObservation {
    pub device: String,
    pub probe: String,
    pub diagnostics: String,
}

/// 真实语音命令探针汇总输入。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealRoundtripProbeInput {
    pub run_id: String,
    pub platform: String,
    pub rust_binary_sha256: String,
    pub audio_input: VoiceRealAudioInputObservation,
    pub stt: VoiceRealSttObservation,
    pub tts: VoiceRealTtsObservation,
    pub audio_output: VoiceRealAudioOutputObservation,
}

/// 真实语音外部执行器阻塞报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRealRoundtripBlockedReport {
    pub scenario: String,
    pub marker: String,
    pub blocked: bool,
    pub run_id: String,
    pub platform: String,
    pub missing_requirements: Vec<String>,
    pub diagnostics: String,
}

/// 渲染真实 STT/TTS roundtrip 外部证据模板。
pub fn render_real_voice_roundtrip_evidence_template_json() -> String {
    serde_json::json!({
        "template": true,
        "scenario": "voice_real_stt_tts_roundtrip",
        "marker": "voice_roundtrip=ok",
        "run_id": "填入真实运行 ID",
        "platform": "填入真实平台",
        "rust_binary_sha256": "填入 Rust CLI 二进制 sha256",
        "provider_injection_verified": true,
        "provider_injection_trace": "填入真实 provider 注入日志或 trace ID",
        "audio_input_captured": true,
        "audio_input_device": "填入真实输入设备或音频样本",
        "audio_input_real": true,
        "audio_input_sample_count": 16000,
        "stt_provider_real": true,
        "stt_provider_name": "填入真实 STT provider，不能是 fake/mock/offline/test",
        "recognized_text_non_empty": true,
        "recognized_text": "填入真实识别文本",
        "stt_duration_ms": 1,
        "tts_provider_real": true,
        "tts_provider_name": "填入真实 TTS provider，不能是 fake/mock/offline/test",
        "tts_provider_injection_trace": "填入真实 TTS provider 注入日志或 trace ID",
        "tts_audio_generated": true,
        "tts_audio_sample_count": 16000,
        "audio_output_verified": true,
        "audio_output_device": "填入真实输出设备或音频校验方式",
        "audio_output_probe": "填入播放设备、loopback、checksum 或能量检测方式",
        "diagnostics": "填入真实运行诊断摘要"
    })
    .to_string()
}

/// 渲染真实语音外部执行器阻塞报告。
pub fn render_real_voice_roundtrip_blocked_report_json(
    run_id: impl Into<String>,
    platform: impl Into<String>,
    missing_requirements: Vec<String>,
    diagnostics: impl Into<String>,
) -> String {
    let report = VoiceRealRoundtripBlockedReport {
        scenario: "voice_real_stt_tts_roundtrip".to_string(),
        marker: "voice_roundtrip=blocked".to_string(),
        blocked: true,
        run_id: run_id.into(),
        platform: platform.into(),
        missing_requirements,
        diagnostics: diagnostics.into(),
    };
    serde_json::to_string_pretty(&report).unwrap_or_else(|_| {
        r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=blocked","blocked":true}"#
            .to_string()
    })
}

/// 从外部真实观测结果构造并校验通过证据 JSON。
pub fn render_real_voice_roundtrip_evidence_json(
    input: VoiceRealRoundtripEvidenceInput,
) -> Result<String, VoiceError> {
    let value = serde_json::json!({
        "scenario": "voice_real_stt_tts_roundtrip",
        "marker": "voice_roundtrip=ok",
        "run_id": input.run_id,
        "platform": input.platform,
        "rust_binary_sha256": input.rust_binary_sha256,
        "provider_injection_verified": true,
        "provider_injection_trace": input.provider_injection_trace,
        "audio_input_captured": true,
        "audio_input_device": input.audio_input_device,
        "audio_input_real": true,
        "audio_input_sample_count": input.audio_input_sample_count,
        "stt_provider_real": true,
        "stt_provider_name": input.stt_provider_name,
        "recognized_text_non_empty": !input.recognized_text.trim().is_empty(),
        "recognized_text": input.recognized_text,
        "stt_duration_ms": input.stt_duration_ms,
        "tts_provider_real": true,
        "tts_provider_name": input.tts_provider_name,
        "tts_provider_injection_trace": input.tts_provider_injection_trace,
        "tts_audio_generated": true,
        "tts_audio_sample_count": input.tts_audio_sample_count,
        "audio_output_verified": true,
        "audio_output_device": input.audio_output_device,
        "audio_output_probe": input.audio_output_probe,
        "diagnostics": input.diagnostics
    });
    verify_real_voice_roundtrip_evidence_value(&value)?;
    serde_json::to_string_pretty(&value).map_err(|error| {
        VoiceError::ConfigError(t_with_params(
            "voice.evidenceJsonSerializeFailed",
            &[("error", &error.to_string())],
        ))
    })
}

/// 从真实语音命令探针观测构造并校验证据 JSON。
///
/// 该函数只归一化外部 runner 已经完成的真实观测结果；真实麦克风/fixture、STT、TTS 和
/// 输出 probe 任一缺失都会在现有 strict verifier 中失败。
pub fn render_real_voice_roundtrip_probe_evidence_json(
    input: VoiceRealRoundtripProbeInput,
) -> Result<String, VoiceError> {
    let diagnostics = [
        input.audio_input.diagnostics.clone(),
        input.stt.diagnostics.clone(),
        input.tts.diagnostics.clone(),
        input.audio_output.diagnostics.clone(),
    ]
    .into_iter()
    .filter(|item| !item.trim().is_empty())
    .collect::<Vec<_>>()
    .join(" | ");
    render_real_voice_roundtrip_evidence_json(VoiceRealRoundtripEvidenceInput {
        run_id: input.run_id,
        platform: input.platform,
        rust_binary_sha256: input.rust_binary_sha256,
        provider_injection_trace: input.stt.provider_injection_trace,
        audio_input_device: input.audio_input.device,
        audio_input_sample_count: input.audio_input.sample_count,
        stt_provider_name: input.stt.provider_name,
        recognized_text: input.stt.recognized_text,
        stt_duration_ms: input.stt.duration_ms,
        tts_provider_name: input.tts.provider_name,
        tts_provider_injection_trace: input.tts.provider_injection_trace,
        tts_audio_sample_count: input.tts.audio_sample_count,
        audio_output_device: input.audio_output.device,
        audio_output_probe: input.audio_output.probe,
        diagnostics,
    })
}

/// 校验真实 STT/TTS roundtrip 外部 E2E 证据 JSON。
///
/// 该函数只接受真实运行产生的结构化证据；模板、fake/offline provider、空识别文本、
/// 未注入 provider、无音频样本或没有输出校验的证据都会被拒绝。
pub fn verify_real_voice_roundtrip_evidence_json(
    text: &str,
) -> Result<VoiceRealRoundtripEvidenceReport, VoiceError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
        VoiceError::ConfigError(t_with_params(
            "voice.evidenceJsonInvalid",
            &[("error", &error.to_string())],
        ))
    })?;
    verify_real_voice_roundtrip_evidence_value(&value)
}

/// 校验真实 STT/TTS roundtrip 外部 E2E 证据 JSON value。
pub fn verify_real_voice_roundtrip_evidence_value(
    value: &serde_json::Value,
) -> Result<VoiceRealRoundtripEvidenceReport, VoiceError> {
    if value
        .get("template")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err(VoiceError::ConfigError(t("voice.evidenceStillTemplate")));
    }

    require_voice_string(value, "scenario", Some("voice_real_stt_tts_roundtrip"))?;
    require_voice_string(value, "marker", Some("voice_roundtrip=ok"))?;
    let run_id = require_voice_string(value, "run_id", None)?;
    let platform = require_voice_string(value, "platform", None)?;
    require_voice_sha256(value, "rust_binary_sha256")?;
    require_voice_bool(value, "provider_injection_verified", true)?;
    let provider_injection_trace = require_voice_string(value, "provider_injection_trace", None)?;
    reject_voice_forbidden_substitute_string(
        "provider_injection_trace",
        &provider_injection_trace,
    )?;
    require_voice_bool(value, "audio_input_captured", true)?;
    let audio_input_device = require_voice_string(value, "audio_input_device", None)?;
    reject_voice_forbidden_substitute_string("audio_input_device", &audio_input_device)?;
    require_voice_bool(value, "audio_input_real", true)?;
    let input_sample_count = require_voice_number_at_least(value, "audio_input_sample_count", 1)?;
    require_voice_bool(value, "stt_provider_real", true)?;
    let stt_provider_name = require_voice_provider_name(value, "stt_provider_name")?;
    require_voice_provider_provenance(
        "provider_injection_trace",
        &provider_injection_trace,
        &stt_provider_name,
    )?;
    require_voice_bool(value, "recognized_text_non_empty", true)?;
    let recognized_text = require_voice_string(value, "recognized_text", None)?;
    if recognized_text.trim().is_empty() {
        return Err(VoiceError::ConfigError(t(
            "voice.evidenceRecognizedTextEmpty",
        )));
    }
    require_voice_number_at_least(value, "stt_duration_ms", 1)?;
    require_voice_bool(value, "tts_provider_real", true)?;
    let tts_provider_name = require_voice_provider_name(value, "tts_provider_name")?;
    let tts_provider_injection_trace =
        require_voice_string(value, "tts_provider_injection_trace", None)?;
    reject_voice_forbidden_substitute_string(
        "tts_provider_injection_trace",
        &tts_provider_injection_trace,
    )?;
    require_voice_provider_provenance(
        "tts_provider_injection_trace",
        &tts_provider_injection_trace,
        &tts_provider_name,
    )?;
    require_voice_bool(value, "tts_audio_generated", true)?;
    let tts_audio_sample_count = require_voice_number_at_least(value, "tts_audio_sample_count", 1)?;
    require_voice_bool(value, "audio_output_verified", true)?;
    let audio_output_device = require_voice_string(value, "audio_output_device", None)?;
    reject_voice_forbidden_substitute_string("audio_output_device", &audio_output_device)?;
    let audio_output_probe = require_voice_string(value, "audio_output_probe", None)?;
    reject_voice_audio_output_probe(&audio_output_probe)?;
    let diagnostics = require_voice_string(value, "diagnostics", None)?;
    reject_voice_forbidden_substitute_string("diagnostics", &diagnostics)?;

    Ok(VoiceRealRoundtripEvidenceReport {
        scenario: "voice_real_stt_tts_roundtrip".to_string(),
        run_id,
        platform,
        stt_provider_name,
        tts_provider_name,
        input_sample_count,
        tts_audio_sample_count,
        audio_output_probe,
    })
}

fn require_voice_string(
    value: &serde_json::Value,
    field: &str,
    expected: Option<&str>,
) -> Result<String, VoiceError> {
    let actual = value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| {
            VoiceError::ConfigError(t_with_params(
                "voice.evidenceMissingStringField",
                &[("field", field)],
            ))
        })?;
    if let Some(expected) = expected
        && actual != expected
    {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldMismatch",
            &[("field", field), ("actual", actual), ("expected", expected)],
        )));
    }
    reject_voice_placeholder_string(field, actual)?;
    Ok(actual.to_string())
}

fn reject_voice_placeholder_string(field: &str, actual: &str) -> Result<(), VoiceError> {
    let lowered = actual.to_ascii_lowercase();
    let forbidden = [
        "fill-real",
        "fill real",
        "填入真实",
        "placeholder",
        "<real",
        "<填",
        "todo",
        "tbd",
    ];
    if forbidden.iter().any(|token| lowered.contains(token)) {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldPlaceholder",
            &[("field", field), ("actual", actual)],
        )));
    }
    Ok(())
}

fn reject_voice_forbidden_substitute_string(field: &str, actual: &str) -> Result<(), VoiceError> {
    let lowered = actual.to_ascii_lowercase();
    let forbidden = ["fake", "mock", "offline", "synthetic", "placeholder"];
    if forbidden.iter().any(|token| lowered.contains(token)) {
        return Err(VoiceError::ConfigError(format!(
            "evidence_issue=forbidden_substitute: {}",
            t_with_params(
                "voice.evidenceFieldForbiddenSubstitute",
                &[("field", field), ("actual", actual)],
            )
        )));
    }
    Ok(())
}

fn reject_voice_audio_output_probe(actual: &str) -> Result<(), VoiceError> {
    reject_voice_forbidden_substitute_string("audio_output_probe", actual)?;
    let lowered = actual.to_ascii_lowercase();
    let accepted = ["pcm-energy-checksum:", "loopback", "checksum:", "sha256:"];
    if !accepted.iter().any(|token| lowered.contains(token)) {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceOutputProbeMissing",
            &[("actual", actual)],
        )));
    }
    Ok(())
}

fn require_voice_sha256(value: &serde_json::Value, field: &str) -> Result<String, VoiceError> {
    let actual = require_voice_string(value, field, None)?;
    if actual.len() != 64 || !actual.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldMustBeSha256",
            &[("field", field), ("actual", &actual)],
        )));
    }
    if actual
        .chars()
        .next()
        .map(|first| actual.chars().all(|ch| ch == first))
        .unwrap_or(false)
    {
        return Err(VoiceError::ConfigError(format!(
            "evidence_issue=repeated_sha256: {}",
            t_with_params(
                "voice.evidenceFieldRepeatedSha256",
                &[("field", field), ("actual", &actual)],
            )
        )));
    }
    Ok(actual)
}

fn require_voice_provider_name(
    value: &serde_json::Value,
    field: &str,
) -> Result<String, VoiceError> {
    let name = require_voice_string(value, field, None)?;
    let lowered = name.to_ascii_lowercase();
    if lowered.contains("fake")
        || lowered.contains("mock")
        || lowered.contains("offline")
        || lowered.contains("test")
    {
        return Err(VoiceError::ConfigError(format!(
            "evidence_issue=provider_not_real: {}",
            t_with_params(
                "voice.evidenceFieldNotRealProvider",
                &[("field", field), ("name", &name)],
            )
        )));
    }
    Ok(name)
}

fn require_voice_provider_provenance(
    field: &str,
    trace: &str,
    provider_name: &str,
) -> Result<(), VoiceError> {
    let lowered_trace = trace.to_ascii_lowercase();
    let lowered_provider = provider_name.to_ascii_lowercase();
    if !lowered_trace.contains(&lowered_provider) {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldProviderNotBound",
            &[
                ("field", field),
                ("provider_name", provider_name),
                ("trace", trace),
            ],
        )));
    }
    let provenance_tokens = [
        "provider=",
        "stt_provider=",
        "tts_provider=",
        "voice_stream",
        "voice_service",
        "runtime",
        "injected",
        "endpoint=",
    ];
    if !provenance_tokens
        .iter()
        .any(|token| lowered_trace.contains(token))
    {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldMissingProvenance",
            &[("field", field), ("trace", trace)],
        )));
    }
    Ok(())
}

fn require_voice_bool(
    value: &serde_json::Value,
    field: &str,
    expected: bool,
) -> Result<(), VoiceError> {
    let actual = value
        .get(field)
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| {
            VoiceError::ConfigError(t_with_params(
                "voice.evidenceMissingBoolField",
                &[("field", field)],
            ))
        })?;
    if actual != expected {
        return Err(VoiceError::ConfigError(format!(
            "voice evidence 字段 {field} 不匹配: {actual} != {expected}"
        )));
    }
    Ok(())
}

fn require_voice_number_at_least(
    value: &serde_json::Value,
    field: &str,
    minimum: u64,
) -> Result<u64, VoiceError> {
    let actual = value
        .get(field)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| {
            VoiceError::ConfigError(t_with_params(
                "voice.evidenceMissingNumberField",
                &[("field", field)],
            ))
        })?;
    if actual < minimum {
        return Err(VoiceError::ConfigError(t_with_params(
            "voice.evidenceFieldBelowMinimum",
            &[
                ("field", field),
                ("actual", &actual.to_string()),
                ("minimum", &minimum.to_string()),
            ],
        )));
    }
    Ok(actual)
}

// ============================================================================
// 语音错误
// ============================================================================

/// 语音错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceError {
    /// 提供者错误。
    ProviderError(String),
    /// 音频格式错误。
    AudioFormatError(String),
    /// 配置错误。
    ConfigError(String),
    /// 网络错误。
    NetworkError(String),
    /// 不支持的操作。
    Unsupported(String),
}

impl VoiceError {
    /// 返回稳定错误码。
    pub fn code(&self) -> &'static str {
        match self {
            VoiceError::ProviderError(_) => "voice.provider",
            VoiceError::AudioFormatError(_) => "voice.audio_format",
            VoiceError::ConfigError(_) => "voice.config",
            VoiceError::NetworkError(_) => "voice.network",
            VoiceError::Unsupported(_) => "voice.unsupported",
        }
    }

    /// 返回稳定语言 key。
    pub fn message_key(&self) -> &'static str {
        match self {
            VoiceError::ProviderError(_) => "voice.errors.provider",
            VoiceError::AudioFormatError(_) => "voice.errors.audioFormat",
            VoiceError::ConfigError(_) => "voice.errors.config",
            VoiceError::NetworkError(_) => "voice.errors.network",
            VoiceError::Unsupported(_) => "voice.errors.unsupported",
        }
    }

    /// 返回结构化参数。
    pub fn params(&self) -> BTreeMap<String, String> {
        let mut params = BTreeMap::new();
        match self {
            VoiceError::ProviderError(msg)
            | VoiceError::AudioFormatError(msg)
            | VoiceError::ConfigError(msg)
            | VoiceError::NetworkError(msg)
            | VoiceError::Unsupported(msg) => {
                params.insert("reason".to_string(), msg.clone());
            }
        }
        params
    }

    /// 返回原始诊断信息。
    pub fn detail(&self) -> &str {
        match self {
            VoiceError::ProviderError(msg)
            | VoiceError::AudioFormatError(msg)
            | VoiceError::ConfigError(msg)
            | VoiceError::NetworkError(msg)
            | VoiceError::Unsupported(msg) => msg,
        }
    }
}

impl std::fmt::Display for VoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.code();
        match self {
            VoiceError::ProviderError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("voice.display.providerError", &[("reason", msg)])
            ),
            VoiceError::AudioFormatError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("voice.display.audioFormatError", &[("reason", msg)])
            ),
            VoiceError::ConfigError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("voice.display.configError", &[("reason", msg)])
            ),
            VoiceError::NetworkError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("voice.display.networkError", &[("reason", msg)])
            ),
            VoiceError::Unsupported(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("voice.display.unsupported", &[("reason", msg)])
            ),
        }
    }
}

// ============================================================================
// 流式 STT 会话（对齐 TS services/voiceStreamSTT.ts）
// ============================================================================

/// 流式 STT 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamSttState {
    /// 空闲。
    Idle,
    /// 监听中。
    Listening,
    /// 处理中。
    Processing,
    /// 完成。
    Done,
    /// 错误。
    Error,
}

/// 流式 STT 会话。
#[derive(Debug)]
pub struct StreamSttSession {
    /// 状态。
    state: StreamSttState,
    /// 部分识别结果。
    partial_result: Option<String>,
    /// 最终识别结果。
    final_result: Option<String>,
    /// 累积音频数据。
    audio_buffer: Vec<i16>,
    /// 会话 ID。
    session_id: String,
    /// 开始时间。
    started_at: Option<std::time::Instant>,
}

impl StreamSttSession {
    /// 创建流式 STT 会话。
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            state: StreamSttState::Idle,
            partial_result: None,
            final_result: None,
            audio_buffer: Vec::new(),
            session_id: session_id.into(),
            started_at: None,
        }
    }

    /// 开始监听。
    pub fn start(&mut self) {
        self.state = StreamSttState::Listening;
        self.audio_buffer.clear();
        self.partial_result = None;
        self.final_result = None;
        self.started_at = Some(std::time::Instant::now());
    }

    /// 通过 STT provider 开始流式识别。
    ///
    /// `provider` 是已配置的流式识别后端；函数会先调用 provider 的启动接口，
    /// 成功后重置会话状态。provider 启动失败时会把会话标记为错误。
    pub fn start_with_provider(
        &mut self,
        provider: &mut dyn SttProvider,
    ) -> Result<(), VoiceError> {
        if let Err(error) = provider.start_stream() {
            self.set_error();
            return Err(error);
        }
        self.start();
        Ok(())
    }

    /// 推送音频数据。
    pub fn push_audio(&mut self, samples: &[i16]) {
        if self.state == StreamSttState::Listening {
            self.audio_buffer.extend_from_slice(samples);
        }
    }

    /// 向 provider 推送流式音频并同步会话状态。
    ///
    /// `samples` 是本次追加的 PCM16 样本；只有监听态会接受音频。
    /// provider 返回部分结果时会更新 `partial_result`，返回最终结果时会结束会话。
    pub fn push_audio_with_provider(
        &mut self,
        provider: &mut dyn SttProvider,
        samples: &[i16],
    ) -> Result<Option<SttResult>, VoiceError> {
        self.push_audio(samples);
        if self.state != StreamSttState::Listening {
            return Ok(None);
        }
        match provider.push_stream_audio(samples) {
            Ok(Some(result)) => {
                if result.is_final {
                    self.finish(result.text.clone());
                } else {
                    self.set_partial(result.text.clone());
                }
                Ok(Some(result))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                self.set_error();
                Err(error)
            }
        }
    }

    /// 设置部分识别结果。
    pub fn set_partial(&mut self, text: String) {
        self.partial_result = Some(text);
    }

    /// 完成识别。
    pub fn finish(&mut self, text: String) {
        self.state = StreamSttState::Done;
        self.final_result = Some(text);
    }

    /// 结束 provider 流式识别并保存最终结果。
    ///
    /// `provider` 是与当前会话匹配的流式识别后端；函数会切换到处理中状态，
    /// provider 成功返回后进入完成态，失败则进入错误态。
    pub fn finish_with_provider(
        &mut self,
        provider: &mut dyn SttProvider,
    ) -> Result<SttResult, VoiceError> {
        if self.state == StreamSttState::Listening {
            self.state = StreamSttState::Processing;
        }
        match provider.end_stream() {
            Ok(result) => {
                self.finish(result.text.clone());
                Ok(result)
            }
            Err(error) => {
                self.set_error();
                Err(error)
            }
        }
    }

    /// 标记错误。
    pub fn set_error(&mut self) {
        self.state = StreamSttState::Error;
    }

    /// 获取状态。
    pub fn state(&self) -> StreamSttState {
        self.state
    }

    /// 获取部分结果。
    pub fn partial_result(&self) -> Option<&str> {
        self.partial_result.as_deref()
    }

    /// 获取最终结果。
    pub fn final_result(&self) -> Option<&str> {
        self.final_result.as_deref()
    }

    /// 获取音频缓冲区大小。
    pub fn audio_buffer_len(&self) -> usize {
        self.audio_buffer.len()
    }

    /// 获取会话 ID。
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// 获取持续时间（毫秒）。
    pub fn duration_ms(&self) -> u64 {
        self.started_at
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0)
    }
}

// ============================================================================
// PoemAI voice_stream 协议（对齐 TS services/voiceStreamSTT.ts）
// ============================================================================

/// PoemAI voice_stream WebSocket 路径。
pub const VOICE_STREAM_PATH: &str = "/api/ws/speech_to_text/voice_stream";

/// PoemAI voice_stream keepalive 控制消息。
pub const VOICE_STREAM_KEEPALIVE_MESSAGE: &str = r#"{"type":"KeepAlive"}"#;

/// PoemAI voice_stream 关闭控制消息。
pub const VOICE_STREAM_CLOSE_STREAM_MESSAGE: &str = r#"{"type":"CloseStream"}"#;

/// PoemAI voice_stream 默认 keepalive 间隔。
pub const VOICE_STREAM_KEEPALIVE_INTERVAL_MS: u64 = 8_000;

/// PoemAI voice_stream finalize 超时。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStreamFinalizeTimeouts {
    /// 等待服务端 endpoint 或关闭的兜底超时。
    pub safety_ms: u64,
    /// CloseStream 后没有任何 transcript 数据时的快速超时。
    pub no_data_ms: u64,
}

impl Default for VoiceStreamFinalizeTimeouts {
    fn default() -> Self {
        Self {
            safety_ms: 5_000,
            no_data_ms: 1_500,
        }
    }
}

/// PoemAI voice_stream 连接配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStreamConfig {
    /// WebSocket 基础地址，例如 `wss://api.anthropic.com`。
    pub base_url: String,
    /// STT 语言代码。
    pub language: String,
    /// 采样率。
    pub sample_rate: u32,
    /// 音频通道数。
    pub channels: u8,
    /// endpointing 超时。
    pub endpointing_ms: u64,
    /// utterance end 超时。
    pub utterance_end_ms: u64,
    /// 是否通过 conversation_engine 路由。
    pub use_conversation_engine: bool,
    /// 可选 STT provider 标识。
    pub stt_provider: Option<String>,
    /// 关键词增强参数。
    pub keyterms: Vec<String>,
}

impl VoiceStreamConfig {
    /// 创建 voice_stream 默认配置。
    ///
    /// `base_url` 是 OAuth API 地址转换后的 WebSocket 根地址；函数会使用旧版默认的
    /// linear16、16k、单声道、300ms endpointing 和 1000ms utterance end。
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            language: "en".to_string(),
            sample_rate: 16_000,
            channels: 1,
            endpointing_ms: 300,
            utterance_end_ms: 1_000,
            use_conversation_engine: false,
            stt_provider: None,
            keyterms: Vec::new(),
        }
    }

    /// 启用旧版 Nova 3 conversation_engine 路由。
    pub fn with_nova3_conversation_engine(mut self) -> Self {
        self.use_conversation_engine = true;
        self.stt_provider = Some("deepgram-nova3".to_string());
        self
    }

    /// 设置 STT 语言。
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    /// 设置关键词增强参数。
    pub fn with_keyterms(mut self, keyterms: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keyterms = keyterms.into_iter().map(Into::into).collect();
        self
    }
}

/// 构造 PoemAI voice_stream WebSocket URL。
///
/// `config` 是 voice_stream 连接配置；返回值包含旧版 TS 使用的 query 参数。该函数只做
/// 协议构造，不读取 OAuth token，也不建立网络连接。
pub fn build_voice_stream_url(config: &VoiceStreamConfig) -> Result<String, VoiceError> {
    let base_url = config.base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return Err(VoiceError::ConfigError(t("voice.streamBaseUrlEmpty")));
    }
    if !base_url.starts_with("ws://") && !base_url.starts_with("wss://") {
        return Err(VoiceError::ConfigError(t("voice.streamBaseUrlMustBeWs")));
    }
    if config.sample_rate == 0 {
        return Err(VoiceError::ConfigError(t(
            "voice.streamSampleRateMustBePositive",
        )));
    }
    if config.channels == 0 {
        return Err(VoiceError::ConfigError(t(
            "voice.streamChannelsMustBePositive",
        )));
    }
    validate_voice_stream_keyterms(&config.keyterms)?;

    let mut params = vec![
        ("encoding".to_string(), "linear16".to_string()),
        ("sample_rate".to_string(), config.sample_rate.to_string()),
        ("channels".to_string(), config.channels.to_string()),
        (
            "endpointing_ms".to_string(),
            config.endpointing_ms.to_string(),
        ),
        (
            "utterance_end_ms".to_string(),
            config.utterance_end_ms.to_string(),
        ),
        ("language".to_string(), config.language.clone()),
    ];
    if config.use_conversation_engine {
        params.push(("use_conversation_engine".to_string(), "true".to_string()));
    }
    if let Some(provider) = &config.stt_provider {
        params.push(("stt_provider".to_string(), provider.clone()));
    }
    for keyterm in &config.keyterms {
        params.push(("keyterms".to_string(), keyterm.clone()));
    }

    let query = params
        .into_iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                percent_encode_query(&key),
                percent_encode_query(&value)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    Ok(format!("{base_url}{VOICE_STREAM_PATH}?{query}"))
}

fn validate_voice_stream_keyterms(keyterms: &[String]) -> Result<(), VoiceError> {
    if keyterms.len() > VOICE_MAX_KEYTERMS {
        return Err(VoiceError::ConfigError(format!(
            "voice_stream_issue=too_many_keyterms: {}",
            t_with_params(
                "voice.streamKeytermsExceedMax",
                &[("max", &VOICE_MAX_KEYTERMS.to_string())],
            )
        )));
    }
    for keyterm in keyterms {
        let trimmed = keyterm.trim();
        if trimmed.is_empty() {
            return Err(VoiceError::ConfigError(format!(
                "voice_stream_issue=blank_keyterm: {}",
                t("voice.streamKeytermsNoBlank")
            )));
        }
        if trimmed.len() > 50 {
            return Err(VoiceError::ConfigError(format!(
                "voice_stream_issue=keyterm_too_long: {}",
                t_with_params("voice.streamKeytermTooLong", &[("term", trimmed)])
            )));
        }
    }
    Ok(())
}

/// PoemAI voice_stream 服务端消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceStreamServerMessage {
    /// transcript 文本。
    TranscriptText { text: String },
    /// transcript endpoint。
    TranscriptEndpoint,
    /// transcript 错误。
    TranscriptError {
        /// 错误码。
        error_code: Option<String>,
        /// 错误说明。
        description: Option<String>,
    },
    /// 通用错误。
    Error {
        /// 错误消息。
        message: Option<String>,
    },
}

/// voice_stream finalize 结束来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceStreamFinalizeSource {
    /// CloseStream 后收到 TranscriptEndpoint。
    PostCloseStreamEndpoint,
    /// CloseStream 后没有任何 transcript 数据，快速 no-data 超时。
    NoDataTimeout,
    /// 兜底安全超时。
    SafetyTimeout,
    /// WebSocket 关闭。
    WebSocketClose,
    /// finalize 重复调用或连接已经关闭。
    WebSocketAlreadyClosed,
}

impl VoiceStreamFinalizeSource {
    /// 返回旧版 TS `FinalizeSource` 字符串。
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            VoiceStreamFinalizeSource::PostCloseStreamEndpoint => "post_closestream_endpoint",
            VoiceStreamFinalizeSource::NoDataTimeout => "no_data_timeout",
            VoiceStreamFinalizeSource::SafetyTimeout => "safety_timeout",
            VoiceStreamFinalizeSource::WebSocketClose => "ws_close",
            VoiceStreamFinalizeSource::WebSocketAlreadyClosed => "ws_already_closed",
        }
    }
}

/// voice_stream 结构化错误事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStreamError {
    /// 稳定机器错误码。
    pub code: String,
    /// 语言系统 key。
    pub message_key: String,
    /// provider 原始错误码（如果服务端提供）。
    #[serde(default)]
    pub provider_code: Option<String>,
    /// 翻译参数。
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// 原始诊断详情。
    pub detail: String,
    /// 是否不可恢复。
    pub fatal: bool,
}

/// voice_stream 状态机输出事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceStreamClientEvent {
    /// 发送给服务端的文本控制帧。
    SendText(String),
    /// 发送给服务端的二进制音频帧。
    SendAudio { bytes: usize },
    /// 丢弃 CloseStream 后到达的音频。
    DropAudioAfterClose { bytes: usize },
    /// 向调用方报告 transcript。
    Transcript { text: String, is_final: bool },
    /// 向调用方报告结构化错误。
    StructuredError(VoiceStreamError),
    /// 向调用方报告错误（旧兼容事件）。
    Error { message: String, fatal: bool },
    /// finalize 已解析。
    Finalized { source: VoiceStreamFinalizeSource },
    /// 连接关闭回调。
    Closed,
}

/// voice_stream 客户端纯状态机。
///
/// 该结构不建立 WebSocket；调用方把真实连接事件投递进来，状态机按旧版
/// `services/voiceStreamSTT.ts` 生成 KeepAlive、CloseStream、transcript、错误和 finalize 事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStreamClientState {
    /// 是否使用 Nova 3 路由。
    pub is_nova3: bool,
    /// WebSocket 是否已经打开。
    pub connected: bool,
    /// CloseStream 是否已经发送或连接是否已关闭。
    pub finalized: bool,
    /// finalize 是否已经开始。
    pub finalizing: bool,
    /// HTTP upgrade 是否被拒绝。
    pub upgrade_rejected: bool,
    /// CloseStream 后是否收到过 transcript 数据。
    pub transcript_after_close: bool,
    /// 最近一次尚未最终提交的 transcript。
    pub last_transcript_text: String,
}

impl VoiceStreamClientState {
    /// 创建 voice_stream 状态机。
    pub fn new(is_nova3: bool) -> Self {
        Self {
            is_nova3,
            connected: false,
            finalized: false,
            finalizing: false,
            upgrade_rejected: false,
            transcript_after_close: false,
            last_transcript_text: String::new(),
        }
    }

    /// 处理 WebSocket open 事件。
    ///
    /// 旧版连接打开后立即发送一次 KeepAlive，随后由定时器每 8 秒继续发送。
    pub fn on_open(&mut self) -> Vec<VoiceStreamClientEvent> {
        self.connected = true;
        vec![VoiceStreamClientEvent::SendText(
            VOICE_STREAM_KEEPALIVE_MESSAGE.to_string(),
        )]
    }

    /// 处理周期 keepalive tick。
    pub fn on_keepalive_tick(&self) -> Vec<VoiceStreamClientEvent> {
        if self.connected && !self.finalized {
            vec![VoiceStreamClientEvent::SendText(
                VOICE_STREAM_KEEPALIVE_MESSAGE.to_string(),
            )]
        } else {
            Vec::new()
        }
    }

    /// 发送音频帧。
    pub fn send_audio(&self, bytes: usize) -> Vec<VoiceStreamClientEvent> {
        if !self.connected || bytes == 0 {
            return Vec::new();
        }
        if self.finalized {
            return vec![VoiceStreamClientEvent::DropAudioAfterClose { bytes }];
        }
        vec![VoiceStreamClientEvent::SendAudio { bytes }]
    }

    /// 开始 finalize，并生成 CloseStream。
    pub fn finalize(&mut self) -> Vec<VoiceStreamClientEvent> {
        if self.finalizing || self.finalized || !self.connected {
            return vec![VoiceStreamClientEvent::Finalized {
                source: VoiceStreamFinalizeSource::WebSocketAlreadyClosed,
            }];
        }
        self.finalizing = true;
        self.finalized = true;
        vec![VoiceStreamClientEvent::SendText(
            VOICE_STREAM_CLOSE_STREAM_MESSAGE.to_string(),
        )]
    }

    /// 处理服务端消息。
    pub fn on_server_message(
        &mut self,
        message: VoiceStreamServerMessage,
    ) -> Vec<VoiceStreamClientEvent> {
        match message {
            VoiceStreamServerMessage::TranscriptText { text } => self.on_transcript_text(text),
            VoiceStreamServerMessage::TranscriptEndpoint => self.on_transcript_endpoint(),
            VoiceStreamServerMessage::TranscriptError {
                error_code,
                description,
            } => {
                let (code, provider_code, reason) = match (error_code, description) {
                    (Some(code), Some(description)) => (
                        "voice.stream.transcript_error".to_string(),
                        Some(code),
                        description,
                    ),
                    (Some(code), None) => (
                        "voice.stream.transcript_error".to_string(),
                        Some(code.clone()),
                        code,
                    ),
                    (None, Some(description)) => (
                        "voice.stream.transcript_error".to_string(),
                        None,
                        description,
                    ),
                    (None, None) => (
                        "voice.stream.unknown".to_string(),
                        None,
                        "unknown transcription error".to_string(),
                    ),
                };
                let mut params = BTreeMap::new();
                if let Some(provider_code) = &provider_code {
                    params.insert("providerCode".to_string(), provider_code.clone());
                }
                params.insert("reason".to_string(), reason.clone());
                vec![
                    VoiceStreamClientEvent::StructuredError(VoiceStreamError {
                        code,
                        message_key: "voice.errors.stream".to_string(),
                        provider_code,
                        params,
                        detail: reason.clone(),
                        fatal: false,
                    }),
                    VoiceStreamClientEvent::Error {
                        message: reason,
                        fatal: false,
                    },
                ]
            }
            VoiceStreamServerMessage::Error { message } => {
                let detail = message.unwrap_or_else(|| "unknown voice_stream error".to_string());
                vec![
                    VoiceStreamClientEvent::StructuredError(VoiceStreamError {
                        code: "voice.stream.error".to_string(),
                        message_key: "voice.errors.stream".to_string(),
                        provider_code: None,
                        params: BTreeMap::from([("reason".to_string(), detail.clone())]),
                        detail: detail.clone(),
                        fatal: false,
                    }),
                    VoiceStreamClientEvent::Error {
                        message: detail,
                        fatal: false,
                    },
                ]
            }
        }
    }

    /// 处理 WebSocket close 事件。
    pub fn on_close(&mut self, code: u16, reason: &str) -> Vec<VoiceStreamClientEvent> {
        self.connected = false;
        let mut events = Vec::new();
        self.promote_last_transcript(&mut events, VoiceStreamFinalizeSource::WebSocketClose, true);
        if self.finalizing {
            events.push(VoiceStreamClientEvent::Finalized {
                source: VoiceStreamFinalizeSource::WebSocketClose,
            });
        } else if !self.upgrade_rejected && code != 1000 && code != 1005 {
            let suffix = if reason.is_empty() {
                String::new()
            } else {
                format!(" — {reason}")
            };
            events.push(VoiceStreamClientEvent::Error {
                message: format!("Connection closed: code {code}{suffix}"),
                fatal: false,
            });
        }
        events.push(VoiceStreamClientEvent::Closed);
        events
    }

    /// 处理 HTTP upgrade 被拒绝。
    pub fn on_upgrade_rejected(&mut self, status: u16) -> Vec<VoiceStreamClientEvent> {
        if status == 101 {
            return Vec::new();
        }
        self.upgrade_rejected = true;
        vec![
            VoiceStreamClientEvent::StructuredError(VoiceStreamError {
                code: "voice.stream.upgrade_rejected".to_string(),
                message_key: "voice.errors.streamUpgradeRejected".to_string(),
                provider_code: None,
                params: BTreeMap::from([("status".to_string(), status.to_string())]),
                detail: format!("HTTP {status}"),
                fatal: (400..500).contains(&status),
            }),
            VoiceStreamClientEvent::Error {
                message: format!("HTTP {status}"),
                fatal: (400..500).contains(&status),
            },
        ]
    }

    /// 触发 no-data 超时。
    pub fn on_no_data_timeout(&mut self) -> Vec<VoiceStreamClientEvent> {
        if self.finalizing && !self.transcript_after_close {
            self.resolve_finalize(VoiceStreamFinalizeSource::NoDataTimeout)
        } else {
            Vec::new()
        }
    }

    /// 触发 safety 超时。
    pub fn on_safety_timeout(&mut self) -> Vec<VoiceStreamClientEvent> {
        if self.finalizing {
            self.resolve_finalize(VoiceStreamFinalizeSource::SafetyTimeout)
        } else {
            Vec::new()
        }
    }

    /// 处理 transcript 文本。
    fn on_transcript_text(&mut self, text: String) -> Vec<VoiceStreamClientEvent> {
        let mut events = Vec::new();
        if self.finalized {
            self.transcript_after_close = true;
        }
        if text.is_empty() {
            return events;
        }
        if !self.is_nova3 && !self.last_transcript_text.is_empty() {
            let prev = self.last_transcript_text.trim_start();
            let next = text.trim_start();
            if !prev.is_empty()
                && !next.is_empty()
                && !next.starts_with(prev)
                && !prev.starts_with(next)
            {
                events.push(VoiceStreamClientEvent::Transcript {
                    text: self.last_transcript_text.clone(),
                    is_final: true,
                });
            }
        }
        self.last_transcript_text = text.clone();
        events.push(VoiceStreamClientEvent::Transcript {
            text,
            is_final: false,
        });
        events
    }

    /// 处理 transcript endpoint。
    fn on_transcript_endpoint(&mut self) -> Vec<VoiceStreamClientEvent> {
        let mut events = Vec::new();
        self.promote_last_transcript(
            &mut events,
            VoiceStreamFinalizeSource::PostCloseStreamEndpoint,
            false,
        );
        if self.finalized {
            events.push(VoiceStreamClientEvent::Finalized {
                source: VoiceStreamFinalizeSource::PostCloseStreamEndpoint,
            });
        }
        events
    }

    /// 解析 finalize，并在必要时提升最后的 interim。
    fn resolve_finalize(
        &mut self,
        source: VoiceStreamFinalizeSource,
    ) -> Vec<VoiceStreamClientEvent> {
        let mut events = Vec::new();
        self.promote_last_transcript(&mut events, source, true);
        events.push(VoiceStreamClientEvent::Finalized { source });
        events
    }

    /// 把最后的 interim transcript 提升为 final。
    fn promote_last_transcript(
        &mut self,
        events: &mut Vec<VoiceStreamClientEvent>,
        _source: VoiceStreamFinalizeSource,
        allow_empty_skip: bool,
    ) {
        if self.last_transcript_text.is_empty() {
            if !allow_empty_skip {
                self.last_transcript_text.clear();
            }
            return;
        }
        let text = std::mem::take(&mut self.last_transcript_text);
        events.push(VoiceStreamClientEvent::Transcript {
            text,
            is_final: true,
        });
    }
}

/// 解析 PoemAI voice_stream 服务端 JSON 消息。
pub fn parse_voice_stream_server_message(
    message: &str,
) -> Result<VoiceStreamServerMessage, VoiceError> {
    let value: serde_json::Value = serde_json::from_str(message).map_err(|error| {
        VoiceError::ProviderError(t_with_params(
            "voice.streamJsonInvalid",
            &[("error", &error.to_string())],
        ))
    })?;
    let message_type = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| VoiceError::ProviderError(t("voice.streamMessageMissingType")))?;
    match message_type {
        "TranscriptText" => {
            let text = value
                .get("data")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    VoiceError::ProviderError(t("voice.streamTranscriptTextMissingData"))
                })?;
            Ok(VoiceStreamServerMessage::TranscriptText {
                text: text.to_string(),
            })
        }
        "TranscriptEndpoint" => Ok(VoiceStreamServerMessage::TranscriptEndpoint),
        "TranscriptError" => Ok(VoiceStreamServerMessage::TranscriptError {
            error_code: value
                .get("error_code")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            description: value
                .get("description")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        }),
        "error" => Ok(VoiceStreamServerMessage::Error {
            message: value
                .get("message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        }),
        other => Err(VoiceError::ProviderError(t_with_params(
            "voice.streamUnknownMessageType",
            &[("type", other)],
        ))),
    }
}

/// 对 query 参数做 RFC3986 百分号编码。
fn percent_encode_query(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(*byte))
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

// ============================================================================
// 录音依赖与后端选择（对齐 TS services/voice.ts）
// ============================================================================

/// Rust 语音录音固定采样率。
pub const RECORDING_SAMPLE_RATE: u32 = 16_000;

/// Rust 语音录音固定声道数。
pub const RECORDING_CHANNELS: u16 = 1;

/// SoX 静音停止持续时间。
pub const SOX_SILENCE_DURATION_SECS: &str = "2.0";

/// SoX 静音检测阈值。
pub const SOX_SILENCE_THRESHOLD: &str = "3%";

/// 录音平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingPlatform {
    /// macOS。
    Macos,
    /// Linux。
    Linux,
    /// Windows。
    Windows,
    /// 其他平台。
    Other,
}

/// Linux 平台细分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinuxAudioEnvironment {
    /// 普通 Linux。
    Native,
    /// WSL 环境。
    Wsl,
}

/// 可用于安装 SoX 的包管理器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoicePackageManager {
    /// Homebrew。
    Homebrew,
    /// apt-get。
    AptGet,
    /// dnf。
    Dnf,
    /// pacman。
    Pacman,
}

impl VoicePackageManager {
    /// 返回旧版展示给用户的安装命令。
    pub fn display_command(self) -> &'static str {
        match self {
            VoicePackageManager::Homebrew => "brew install sox",
            VoicePackageManager::AptGet => "sudo apt-get install sox",
            VoicePackageManager::Dnf => "sudo dnf install sox",
            VoicePackageManager::Pacman => "sudo pacman -S sox",
        }
    }
}

/// 录音依赖探测上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingDependencyContext {
    /// 当前平台。
    pub platform: RecordingPlatform,
    /// Linux 平台细分；非 Linux 时忽略。
    pub linux_environment: LinuxAudioEnvironment,
    /// 是否在远程环境内运行。
    pub remote_environment: bool,
    /// native audio 模块是否已加载并可用。
    pub native_audio_available: bool,
    /// Linux native ALSA 后端是否能看到声卡。
    pub linux_has_alsa_cards: bool,
    /// PATH 中是否存在 arecord。
    pub has_arecord: bool,
    /// arecord 是否能实际打开录音设备。
    pub arecord_probe_ok: bool,
    /// PATH 中是否存在 SoX rec 命令。
    pub has_rec: bool,
    /// 可提示的包管理器。
    pub package_manager: Option<VoicePackageManager>,
}

impl Default for RecordingDependencyContext {
    fn default() -> Self {
        Self {
            platform: RecordingPlatform::Other,
            linux_environment: LinuxAudioEnvironment::Native,
            remote_environment: false,
            native_audio_available: false,
            linux_has_alsa_cards: false,
            has_arecord: false,
            arecord_probe_ok: false,
            has_rec: false,
            package_manager: None,
        }
    }
}

/// 录音后端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingBackend {
    /// native cpal/audio-capture 后端。
    NativeAudio,
    /// Linux arecord 后端。
    Arecord,
    /// SoX rec 后端。
    SoxRec,
}

/// 录音可用性决策。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingAvailability {
    /// 是否可录音。
    pub available: bool,
    /// 选中的录音后端。
    pub backend: Option<RecordingBackend>,
    /// 失败原因；成功时为 None。
    pub reason: Option<String>,
    /// 安装提示命令；无明确包管理器时为 None。
    pub install_command: Option<String>,
}

/// 语音依赖检查结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceDependencyCheck {
    /// 依赖是否满足。
    pub available: bool,
    /// 缺失依赖。
    pub missing: Vec<String>,
    /// 安装提示命令。
    pub install_command: Option<String>,
}

/// 选择实际启动录音时使用的后端。
///
/// 该函数迁移旧版 `startRecording()` 的后端优先级：native audio 优先；Windows
/// 没有 fallback；Linux 在 arecord 真实探测通过时优先于 SoX；其他平台 fallback 到 SoX。
pub fn select_recording_backend(context: RecordingDependencyContext) -> Option<RecordingBackend> {
    if context.native_audio_available
        && (context.platform != RecordingPlatform::Linux || context.linux_has_alsa_cards)
    {
        return Some(RecordingBackend::NativeAudio);
    }
    if context.platform == RecordingPlatform::Windows {
        return None;
    }
    if context.platform == RecordingPlatform::Linux
        && context.has_arecord
        && context.arecord_probe_ok
    {
        return Some(RecordingBackend::Arecord);
    }
    if context.has_rec {
        return Some(RecordingBackend::SoxRec);
    }
    None
}

/// 检查旧版 `checkVoiceDependencies()` 语义。
///
/// 该函数只根据调用方提供的探测结果做纯决策，不执行 `spawn` 或文件读取。
pub fn check_voice_dependencies(context: RecordingDependencyContext) -> VoiceDependencyCheck {
    if context.native_audio_available {
        return VoiceDependencyCheck {
            available: true,
            missing: Vec::new(),
            install_command: None,
        };
    }
    if context.platform == RecordingPlatform::Windows {
        return VoiceDependencyCheck {
            available: false,
            missing: vec!["Voice mode requires the native audio module (not loaded)".to_string()],
            install_command: None,
        };
    }
    if context.platform == RecordingPlatform::Linux && context.has_arecord {
        return VoiceDependencyCheck {
            available: true,
            missing: Vec::new(),
            install_command: None,
        };
    }
    if context.has_rec {
        return VoiceDependencyCheck {
            available: true,
            missing: Vec::new(),
            install_command: None,
        };
    }
    VoiceDependencyCheck {
        available: false,
        missing: vec!["sox (rec command)".to_string()],
        install_command: context
            .package_manager
            .map(VoicePackageManager::display_command)
            .map(str::to_string),
    }
}

/// 检查旧版 `checkRecordingAvailability()` 语义。
///
/// 该函数覆盖远程环境、Windows native 必需、WSL 无音频提示、arecord 真实探测和 SoX
/// 安装提示。真实权限弹窗、设备打开和 provider 调用仍由外部 E2E 验证。
pub fn check_recording_availability(context: RecordingDependencyContext) -> RecordingAvailability {
    if context.remote_environment {
        return RecordingAvailability {
            available: false,
            backend: None,
            reason: Some("Voice mode requires microphone access, but no audio device is available in this environment.\n\nTo use voice mode, run Poem Code locally instead.".to_string()),
            install_command: None,
        };
    }
    if context.native_audio_available {
        return RecordingAvailability {
            available: true,
            backend: Some(RecordingBackend::NativeAudio),
            reason: None,
            install_command: None,
        };
    }
    if context.platform == RecordingPlatform::Windows {
        return RecordingAvailability {
            available: false,
            backend: None,
            reason: Some(
                "Voice recording requires the native audio module, which could not be loaded."
                    .to_string(),
            ),
            install_command: None,
        };
    }

    let wsl_no_audio_reason = "Voice mode could not access an audio device in WSL.\n\nWSL2 with WSLg (Windows 11) provides audio via PulseAudio - if you are on Windows 10 or WSL1, run Poem Code in native Windows instead.";
    if context.platform == RecordingPlatform::Linux && context.has_arecord {
        if context.arecord_probe_ok {
            return RecordingAvailability {
                available: true,
                backend: Some(RecordingBackend::Arecord),
                reason: None,
                install_command: None,
            };
        }
        if context.linux_environment == LinuxAudioEnvironment::Wsl {
            return RecordingAvailability {
                available: false,
                backend: None,
                reason: Some(wsl_no_audio_reason.to_string()),
                install_command: None,
            };
        }
    }
    if !context.has_rec {
        if context.platform == RecordingPlatform::Linux
            && context.linux_environment == LinuxAudioEnvironment::Wsl
        {
            return RecordingAvailability {
                available: false,
                backend: None,
                reason: Some(wsl_no_audio_reason.to_string()),
                install_command: None,
            };
        }
        let install_command = context
            .package_manager
            .map(VoicePackageManager::display_command)
            .map(str::to_string);
        let reason = match install_command.as_deref() {
            Some(command) => {
                format!("Voice mode requires SoX for audio recording. Install it with: {command}")
            }
            None => "Voice mode requires SoX for audio recording. Install SoX manually:\n  macOS: brew install sox\n  Ubuntu/Debian: sudo apt-get install sox\n  Fedora: sudo dnf install sox".to_string(),
        };
        return RecordingAvailability {
            available: false,
            backend: None,
            reason: Some(reason),
            install_command,
        };
    }
    RecordingAvailability {
        available: true,
        backend: Some(RecordingBackend::SoxRec),
        reason: None,
        install_command: None,
    }
}

// ============================================================================
// 语音关键词库（对齐 TS services/voiceKeyterms.ts）
// ============================================================================

/// 旧版 voice_stream STT 全局 keyterms。
///
/// 这些词来自 `src/services/voiceKeyterms.ts`，用于给真实 STT provider 提供编码领域词汇提示。
/// “Poem”和“PoemAI”由服务端基础 keyterms 提供，这里按旧版保持不重复注入。
pub const VOICE_GLOBAL_KEYTERMS: &[&str] = &[
    "MCP",
    "symlink",
    "grep",
    "regex",
    "localhost",
    "codebase",
    "TypeScript",
    "JSON",
    "OAuth",
    "webhook",
    "gRPC",
    "dotfiles",
    "subagent",
    "worktree",
];

/// voice_stream STT keyterms 最大数量。
pub const VOICE_MAX_KEYTERMS: usize = 50;

/// voice_stream STT keyterms 构建上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceKeytermsContext {
    /// 项目根目录；只使用 basename 作为短语 keyterm。
    pub project_root: Option<String>,
    /// 当前 git 分支名；会按标识符拆词。
    pub git_branch: Option<String>,
    /// 最近访问文件；只从文件 stem 中拆词。
    pub recent_files: Vec<String>,
}

impl VoiceKeytermsContext {
    /// 创建空上下文。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置项目根目录。
    pub fn with_project_root(mut self, project_root: impl Into<String>) -> Self {
        self.project_root = Some(project_root.into());
        self
    }

    /// 设置 git 分支名。
    pub fn with_git_branch(mut self, git_branch: impl Into<String>) -> Self {
        self.git_branch = Some(git_branch.into());
        self
    }

    /// 设置最近文件。
    pub fn with_recent_files(mut self, files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.recent_files = files.into_iter().map(Into::into).collect();
        self
    }
}

/// 拆分旧版 voice keyterms 标识符。
///
/// 支持 camelCase、PascalCase、kebab-case、snake_case、路径段和空白分隔；
/// 长度小于等于 2 或大于 20 的片段会被丢弃，避免给 STT provider 注入噪声。
pub fn split_voice_identifier(name: &str) -> Vec<String> {
    let mut expanded = String::with_capacity(name.len());
    let mut previous_lowercase = false;
    for ch in name.chars() {
        if previous_lowercase && ch.is_ascii_uppercase() {
            expanded.push(' ');
        }
        previous_lowercase = ch.is_ascii_lowercase();
        expanded.push(ch);
    }

    expanded
        .split(|ch: char| matches!(ch, '-' | '_' | '.' | '/' | '\\') || ch.is_whitespace())
        .map(str::trim)
        .filter(|word| word.len() > 2 && word.len() <= 20)
        .map(str::to_string)
        .collect()
}

/// 构建 voice_stream STT keyterms。
///
/// 该函数迁移旧版 `getVoiceKeyterms()` 的确定性规则：全局编码术语、项目根 basename、
/// git 分支拆词、最近文件名拆词、按插入顺序去重，并限制最多 50 条。
pub fn build_voice_keyterms(context: &VoiceKeytermsContext) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();

    for term in VOICE_GLOBAL_KEYTERMS {
        push_voice_keyterm(&mut terms, &mut seen, term);
    }

    if let Some(project_root) = context.project_root.as_deref()
        && let Some(name) = path_basename(project_root)
        && name.len() > 2
        && name.len() <= 50
    {
        push_voice_keyterm(&mut terms, &mut seen, name);
    }

    if let Some(branch) = context.git_branch.as_deref() {
        for word in split_voice_identifier(branch) {
            push_voice_keyterm(&mut terms, &mut seen, &word);
        }
    }

    for file_path in &context.recent_files {
        if terms.len() >= VOICE_MAX_KEYTERMS {
            break;
        }
        for word in voice_file_name_words(file_path) {
            push_voice_keyterm(&mut terms, &mut seen, &word);
            if terms.len() >= VOICE_MAX_KEYTERMS {
                break;
            }
        }
    }

    terms.truncate(VOICE_MAX_KEYTERMS);
    terms
}

fn voice_file_name_words(file_path: &str) -> Vec<String> {
    let Some(name) = path_basename(file_path) else {
        return Vec::new();
    };
    let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name);
    split_voice_identifier(stem)
}

fn path_basename(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\'])
        .find(|segment| !segment.trim().is_empty())
}

fn push_voice_keyterm(terms: &mut Vec<String>, seen: &mut HashSet<String>, term: &str) {
    if terms.len() >= VOICE_MAX_KEYTERMS || term.trim().is_empty() {
        return;
    }
    let term = term.trim();
    if seen.insert(term.to_string()) {
        terms.push(term.to_string());
    }
}

/// 语音关键词库。
#[derive(Debug)]
pub struct VoiceKeywordLibrary {
    /// 关键词集合（按类别分组）。
    categories: HashMap<String, Vec<VoiceKeyword>>,
}

impl VoiceKeywordLibrary {
    /// 创建关键词库。
    pub fn new() -> Self {
        Self {
            categories: HashMap::new(),
        }
    }

    /// 添加类别。
    pub fn add_category(&mut self, category: impl Into<String>) {
        self.categories.entry(category.into()).or_default();
    }

    /// 添加关键词到类别。
    pub fn add_keyword(&mut self, category: impl Into<String>, keyword: VoiceKeyword) {
        self.categories
            .entry(category.into())
            .or_default()
            .push(keyword);
    }

    /// 获取类别下的关键词。
    pub fn keywords_in_category(&self, category: &str) -> Option<&Vec<VoiceKeyword>> {
        self.categories.get(category)
    }

    /// 获取所有类别。
    pub fn categories(&self) -> Vec<&str> {
        self.categories.keys().map(|s| s.as_str()).collect()
    }

    /// 构建检测器。
    pub fn build_detector(&self) -> VoiceKeywordDetector {
        let keywords: Vec<VoiceKeyword> = self
            .categories
            .values()
            .flat_map(|kws| kws.iter().cloned())
            .collect();
        VoiceKeywordDetector::new(keywords)
    }

    /// 加载默认关键词库。
    pub fn with_defaults() -> Self {
        let mut lib = Self::new();

        // 命令类别
        lib.add_category("commands");
        for cmd in default_voice_commands() {
            lib.add_keyword(
                "commands",
                VoiceKeyword {
                    keyword: cmd.spoken,
                    sensitivity: 0.8,
                },
            );
        }

        // 系统类别
        lib.add_category("system");
        lib.add_keyword(
            "system",
            VoiceKeyword {
                keyword: "hey assistant".to_string(),
                sensitivity: 0.9,
            },
        );
        lib.add_keyword(
            "system",
            VoiceKeyword {
                keyword: "stop listening".to_string(),
                sensitivity: 0.7,
            },
        );

        lib
    }
}

impl Default for VoiceKeywordLibrary {
    fn default() -> Self {
        Self::with_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct FakeSttProvider {
        text: String,
        pushed_audio: Vec<i16>,
        stream_started: bool,
    }

    impl FakeSttProvider {
        fn new(text: impl Into<String>) -> Self {
            Self {
                text: text.into(),
                pushed_audio: Vec::new(),
                stream_started: false,
            }
        }

        fn result(&self, is_final: bool, duration_ms: u64) -> SttResult {
            SttResult {
                text: self.text.clone(),
                confidence: 0.91,
                language: Some("en-US".to_string()),
                is_final,
                duration_ms,
            }
        }
    }

    impl SttProvider for FakeSttProvider {
        fn recognize(&self, audio: &[i16]) -> Result<SttResult, VoiceError> {
            if audio.is_empty() {
                return Err(VoiceError::AudioFormatError("empty audio".to_string()));
            }
            Ok(self.result(true, audio.len() as u64))
        }

        fn start_stream(&mut self) -> Result<(), VoiceError> {
            self.stream_started = true;
            self.pushed_audio.clear();
            Ok(())
        }

        fn push_stream_audio(&mut self, audio: &[i16]) -> Result<Option<SttResult>, VoiceError> {
            if !self.stream_started {
                return Err(VoiceError::ProviderError("stream not started".to_string()));
            }
            self.pushed_audio.extend_from_slice(audio);
            Ok(Some(self.result(false, self.pushed_audio.len() as u64)))
        }

        fn end_stream(&mut self) -> Result<SttResult, VoiceError> {
            if !self.stream_started {
                return Err(VoiceError::ProviderError("stream not started".to_string()));
            }
            self.stream_started = false;
            Ok(self.result(true, self.pushed_audio.len() as u64))
        }

        fn name(&self) -> &str {
            "fake-stt"
        }
    }

    #[derive(Debug)]
    struct FakeTtsProvider;

    impl TtsProvider for FakeTtsProvider {
        fn synthesize(&self, text: &str) -> Result<Vec<i16>, VoiceError> {
            if text.trim().is_empty() {
                return Err(VoiceError::ConfigError("empty text".to_string()));
            }
            Ok(text.bytes().map(i16::from).collect())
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
                provider: TtsProviderType::Local,
            }]
        }

        fn name(&self) -> &str {
            "fake-tts"
        }
    }

    #[test]
    fn voice_mode_cycle() {
        assert_eq!(VoiceMode::Off.next(), VoiceMode::SttOnly);
        assert_eq!(VoiceMode::SttOnly.next(), VoiceMode::TtsOnly);
        assert_eq!(VoiceMode::TtsOnly.next(), VoiceMode::FullDuplex);
        assert_eq!(VoiceMode::FullDuplex.next(), VoiceMode::Off);
    }

    #[test]
    fn voice_mode_capabilities() {
        assert!(!VoiceMode::Off.supports_recording());
        assert!(VoiceMode::SttOnly.supports_recording());
        assert!(!VoiceMode::SttOnly.supports_playback());
        assert!(VoiceMode::TtsOnly.supports_playback());
        assert!(!VoiceMode::TtsOnly.supports_recording());
        assert!(VoiceMode::FullDuplex.supports_recording());
        assert!(VoiceMode::FullDuplex.supports_playback());
    }

    #[test]
    fn voice_service_lifecycle() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        assert!(!svc.is_enabled());
        assert!(!svc.start_recording());

        svc.set_mode(VoiceMode::FullDuplex);
        assert!(svc.is_enabled());
        assert!(svc.start_recording());
        assert!(svc.is_recording());
        svc.stop_recording();
        assert!(!svc.is_recording());
    }

    #[test]
    fn voice_service_audio_buffer() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        svc.set_mode(VoiceMode::SttOnly);
        svc.start_recording();
        svc.write_audio(&[100, 200, 300]);
        svc.write_audio(&[400, 500]);
        let audio = svc.get_recorded_audio();
        assert_eq!(audio, vec![100, 200, 300, 400, 500]);
    }

    #[test]
    fn voice_service_mode_switch_stops_recording() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        svc.set_mode(VoiceMode::SttOnly);
        svc.start_recording();
        assert!(svc.is_recording());
        svc.set_mode(VoiceMode::TtsOnly);
        assert!(!svc.is_recording());
    }

    #[test]
    fn parse_voice_command_exact() {
        let cmds = default_voice_commands();
        assert_eq!(parse_voice_command("help", &cmds), Some("/help".into()));
        assert_eq!(parse_voice_command("Help", &cmds), Some("/help".into()));
        assert_eq!(parse_voice_command("clear", &cmds), Some("/clear".into()));
    }

    #[test]
    fn parse_voice_command_slash() {
        let cmds = default_voice_commands();
        assert_eq!(
            parse_voice_command("/custom arg", &cmds),
            Some("/custom arg".into())
        );
    }

    #[test]
    fn parse_voice_command_none() {
        let cmds = default_voice_commands();
        assert_eq!(parse_voice_command("hello world", &cmds), None);
    }

    #[test]
    fn keyword_detector_detect() {
        let detector = VoiceKeywordDetector::new(vec![
            VoiceKeyword {
                keyword: "hey assistant".into(),
                sensitivity: 0.9,
            },
            VoiceKeyword {
                keyword: "stop".into(),
                sensitivity: 0.5,
            },
        ]);
        let result = detector.detect("hey assistant, help me").unwrap();
        assert_eq!(result.keyword, "hey assistant");
        assert!((result.confidence - 0.9).abs() < f32::EPSILON);
    }

    #[test]
    fn keyword_detector_multiple() {
        let detector = VoiceKeywordDetector::new(vec![
            VoiceKeyword {
                keyword: "hello".into(),
                sensitivity: 0.8,
            },
            VoiceKeyword {
                keyword: "world".into(),
                sensitivity: 0.6,
            },
        ]);
        let results = detector.detect_all("hello world");
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn keyword_detector_none() {
        let detector = VoiceKeywordDetector::new(vec![VoiceKeyword {
            keyword: "test".into(),
            sensitivity: 0.5,
        }]);
        assert!(detector.detect("nothing here").is_none());
    }

    #[test]
    fn audio_ring_buffer() {
        let mut buf = AudioRingBuffer::new(5);
        assert!(buf.is_empty());
        buf.write(&[1, 2, 3]);
        assert_eq!(buf.read(), vec![1, 2, 3]);
        buf.write(&[4, 5, 6, 7]);
        assert!(buf.is_full());
        assert_eq!(buf.read(), vec![3, 4, 5, 6, 7]);
        buf.clear();
        assert!(buf.is_empty());
    }

    #[test]
    fn voice_service_process_input() {
        let svc = VoiceService::new(VoiceConfig::default());
        assert_eq!(svc.process_voice_input("help"), Some("/help".into()));
        assert_eq!(svc.process_voice_input("random speech"), None);
    }

    #[test]
    fn voice_service_add_command() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        svc.add_command(VoiceCommand {
            spoken: "deploy".into(),
            command: "/deploy prod".into(),
            description: "Deploy to production".into(),
        });
        assert_eq!(
            svc.process_voice_input("deploy"),
            Some("/deploy prod".into())
        );
    }

    #[test]
    fn voice_service_recognizes_recorded_command_with_provider() {
        let config = VoiceConfig {
            mode: VoiceMode::SttOnly,
            ..VoiceConfig::default()
        };
        let mut svc =
            VoiceService::with_stt_provider(config, Box::new(FakeSttProvider::new("help")));

        assert!(svc.start_recording());
        svc.write_audio(&[1, 2, 3, 4]);
        svc.stop_recording();

        let recognition = svc.recognize_recorded_command().unwrap();
        assert_eq!(recognition.result.text, "help");
        assert_eq!(recognition.command, Some("/help".to_string()));
        assert_eq!(svc.last_stt_result().unwrap().text, "help");
    }

    #[test]
    fn voice_service_recognition_requires_provider_and_audio() {
        let config = VoiceConfig {
            mode: VoiceMode::SttOnly,
            ..VoiceConfig::default()
        };
        let mut svc = VoiceService::new(config);

        let empty_error = svc.recognize_recorded_audio().unwrap_err();
        assert!(matches!(empty_error, VoiceError::AudioFormatError(_)));

        assert!(svc.start_recording());
        svc.write_audio(&[10, 20]);
        svc.stop_recording();
        let provider_error = svc.recognize_recorded_audio().unwrap_err();
        assert!(matches!(provider_error, VoiceError::Unsupported(_)));
    }

    #[test]
    fn voice_service_synthesizes_and_tracks_playback() {
        let config = VoiceConfig {
            mode: VoiceMode::TtsOnly,
            ..VoiceConfig::default()
        };
        let mut svc = VoiceService::new(config);
        svc.set_tts_provider(Box::new(FakeTtsProvider));

        let playback = svc.speak_text("ok").unwrap();
        assert_eq!(playback.provider, "fake-tts");
        assert_eq!(playback.sample_count, 2);
        assert_eq!(svc.playback_audio(), vec![111, 107]);
        assert!(svc.is_playing());
    }

    #[test]
    fn voice_service_tts_requires_supported_mode_and_provider() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        let mode_error = svc.speak_text("hello").unwrap_err();
        assert!(matches!(mode_error, VoiceError::Unsupported(_)));

        svc.set_mode(VoiceMode::TtsOnly);
        let provider_error = svc.speak_text("hello").unwrap_err();
        assert!(matches!(provider_error, VoiceError::Unsupported(_)));
    }

    #[test]
    fn voice_service_cycle_mode() {
        let mut svc = VoiceService::new(VoiceConfig::default());
        assert_eq!(svc.config().mode, VoiceMode::Off);
        svc.cycle_mode();
        assert_eq!(svc.config().mode, VoiceMode::SttOnly);
        svc.cycle_mode();
        assert_eq!(svc.config().mode, VoiceMode::TtsOnly);
        svc.cycle_mode();
        assert_eq!(svc.config().mode, VoiceMode::FullDuplex);
        svc.cycle_mode();
        assert_eq!(svc.config().mode, VoiceMode::Off);
    }

    // --- 流式 STT 测试 ---

    #[test]
    fn stream_stt_session_lifecycle() {
        let mut session = StreamSttSession::new("s1");
        assert_eq!(session.state(), StreamSttState::Idle);

        session.start();
        assert_eq!(session.state(), StreamSttState::Listening);

        session.push_audio(&[100, 200, 300]);
        assert_eq!(session.audio_buffer_len(), 3);

        session.set_partial("hello".to_string());
        assert_eq!(session.partial_result(), Some("hello"));

        session.finish("hello world".to_string());
        assert_eq!(session.state(), StreamSttState::Done);
        assert_eq!(session.final_result(), Some("hello world"));
    }

    #[test]
    fn stream_stt_session_drives_provider_lifecycle() {
        let mut provider = FakeSttProvider::new("status");
        let mut session = StreamSttSession::new("s1");

        session.start_with_provider(&mut provider).unwrap();
        assert_eq!(session.state(), StreamSttState::Listening);

        let partial = session
            .push_audio_with_provider(&mut provider, &[100, 200])
            .unwrap()
            .unwrap();
        assert!(!partial.is_final);
        assert_eq!(session.partial_result(), Some("status"));
        assert_eq!(session.audio_buffer_len(), 2);

        let final_result = session.finish_with_provider(&mut provider).unwrap();
        assert!(final_result.is_final);
        assert_eq!(session.state(), StreamSttState::Done);
        assert_eq!(session.final_result(), Some("status"));
    }

    #[test]
    fn stream_stt_session_error() {
        let mut session = StreamSttSession::new("s1");
        session.start();
        session.set_error();
        assert_eq!(session.state(), StreamSttState::Error);
    }

    #[test]
    fn stream_stt_duration() {
        let mut session = StreamSttSession::new("s1");
        session.start();
        assert!(session.duration_ms() < 100);
    }

    #[test]
    fn voice_stream_url_matches_legacy_query_contract() {
        let config = VoiceStreamConfig::new("wss://api.example.com/")
            .with_language("zh-CN")
            .with_keyterms(["Rust", "Poem AI"]);
        let url = build_voice_stream_url(&config).unwrap();

        assert!(url.starts_with("wss://api.example.com/api/ws/speech_to_text/voice_stream?"));
        assert!(url.contains("encoding=linear16"));
        assert!(url.contains("sample_rate=16000"));
        assert!(url.contains("channels=1"));
        assert!(url.contains("endpointing_ms=300"));
        assert!(url.contains("utterance_end_ms=1000"));
        assert!(url.contains("language=zh-CN"));
        assert!(url.contains("keyterms=Rust"));
        assert!(url.contains("keyterms=Poem%20AI"));
    }

    #[test]
    fn voice_stream_url_supports_nova3_route() {
        let config =
            VoiceStreamConfig::new("wss://api.example.com").with_nova3_conversation_engine();
        let url = build_voice_stream_url(&config).unwrap();

        assert!(url.contains("use_conversation_engine=true"));
        assert!(url.contains("stt_provider=deepgram-nova3"));
    }

    #[test]
    fn voice_stream_url_rejects_invalid_config() {
        assert!(
            build_voice_stream_url(&VoiceStreamConfig::new("https://api.example.com")).is_err()
        );

        let mut config = VoiceStreamConfig::new("wss://api.example.com");
        config.sample_rate = 0;
        assert!(build_voice_stream_url(&config).is_err());

        let mut config = VoiceStreamConfig::new("wss://api.example.com");
        config.channels = 0;
        assert!(build_voice_stream_url(&config).is_err());
    }

    #[test]
    fn voice_stream_url_rejects_invalid_keyterms() {
        let too_many = VoiceStreamConfig::new("wss://api.example.com")
            .with_keyterms((0..=VOICE_MAX_KEYTERMS).map(|index| format!("term{index}")));
        let error = build_voice_stream_url(&too_many).unwrap_err();
        assert!(error.to_string().contains("keyterms"));

        let blank = VoiceStreamConfig::new("wss://api.example.com").with_keyterms(["Rust", "  "]);
        let error = build_voice_stream_url(&blank).unwrap_err();
        assert!(error.detail().contains("voice_stream_issue=blank_keyterm"));

        let too_long =
            VoiceStreamConfig::new("wss://api.example.com").with_keyterms([String::from(
                "this voice keyterm phrase is longer than the legacy limit",
            )]);
        let error = build_voice_stream_url(&too_long).unwrap_err();
        assert!(
            error
                .detail()
                .contains("voice_stream_issue=keyterm_too_long")
        );
    }

    #[test]
    fn voice_stream_control_messages_match_legacy_wire_contract() {
        assert_eq!(VOICE_STREAM_KEEPALIVE_MESSAGE, r#"{"type":"KeepAlive"}"#);
        assert_eq!(
            VOICE_STREAM_CLOSE_STREAM_MESSAGE,
            r#"{"type":"CloseStream"}"#
        );
        assert_eq!(VOICE_STREAM_KEEPALIVE_INTERVAL_MS, 8_000);
        assert_eq!(VoiceStreamFinalizeTimeouts::default().safety_ms, 5_000);
        assert_eq!(VoiceStreamFinalizeTimeouts::default().no_data_ms, 1_500);
    }

    #[test]
    fn voice_stream_server_messages_parse_transcript_and_errors() {
        assert_eq!(
            parse_voice_stream_server_message(r#"{"type":"TranscriptText","data":"hello"}"#)
                .unwrap(),
            VoiceStreamServerMessage::TranscriptText {
                text: "hello".to_string()
            }
        );
        assert_eq!(
            parse_voice_stream_server_message(r#"{"type":"TranscriptEndpoint"}"#).unwrap(),
            VoiceStreamServerMessage::TranscriptEndpoint
        );
        assert_eq!(
            parse_voice_stream_server_message(
                r#"{"type":"TranscriptError","error_code":"bad_audio","description":"no speech"}"#
            )
            .unwrap(),
            VoiceStreamServerMessage::TranscriptError {
                error_code: Some("bad_audio".to_string()),
                description: Some("no speech".to_string())
            }
        );
        assert_eq!(
            parse_voice_stream_server_message(r#"{"type":"error","message":"closed"}"#).unwrap(),
            VoiceStreamServerMessage::Error {
                message: Some("closed".to_string())
            }
        );
    }

    #[test]
    fn voice_stream_server_messages_reject_invalid_shapes() {
        assert!(parse_voice_stream_server_message("not-json").is_err());
        assert!(parse_voice_stream_server_message(r#"{"type":"TranscriptText"}"#).is_err());
        assert!(parse_voice_stream_server_message(r#"{"type":"Unknown"}"#).is_err());
        assert!(parse_voice_stream_server_message(r#"{"data":"hello"}"#).is_err());
    }

    #[test]
    fn voice_stream_client_state_matches_legacy_finalize_flow() {
        let mut state = VoiceStreamClientState::new(false);
        assert_eq!(
            state.on_open(),
            vec![VoiceStreamClientEvent::SendText(
                VOICE_STREAM_KEEPALIVE_MESSAGE.to_string()
            )]
        );
        assert_eq!(
            state.send_audio(320),
            vec![VoiceStreamClientEvent::SendAudio { bytes: 320 }]
        );
        assert_eq!(
            state.on_server_message(VoiceStreamServerMessage::TranscriptText {
                text: "hello".to_string()
            }),
            vec![VoiceStreamClientEvent::Transcript {
                text: "hello".to_string(),
                is_final: false
            }]
        );
        assert_eq!(
            state.finalize(),
            vec![VoiceStreamClientEvent::SendText(
                VOICE_STREAM_CLOSE_STREAM_MESSAGE.to_string()
            )]
        );
        assert_eq!(
            state.send_audio(64),
            vec![VoiceStreamClientEvent::DropAudioAfterClose { bytes: 64 }]
        );
        assert_eq!(
            state.on_server_message(VoiceStreamServerMessage::TranscriptEndpoint),
            vec![
                VoiceStreamClientEvent::Transcript {
                    text: "hello".to_string(),
                    is_final: true
                },
                VoiceStreamClientEvent::Finalized {
                    source: VoiceStreamFinalizeSource::PostCloseStreamEndpoint
                }
            ]
        );
    }

    #[test]
    fn voice_stream_client_state_promotes_interim_on_timers_and_close() {
        let mut no_data = VoiceStreamClientState::new(false);
        no_data.on_open();
        no_data.finalize();
        assert_eq!(
            no_data.on_no_data_timeout(),
            vec![VoiceStreamClientEvent::Finalized {
                source: VoiceStreamFinalizeSource::NoDataTimeout
            }]
        );

        let mut safety = VoiceStreamClientState::new(false);
        safety.on_open();
        safety.on_server_message(VoiceStreamServerMessage::TranscriptText {
            text: "partial".to_string(),
        });
        safety.finalize();
        assert_eq!(
            safety.on_safety_timeout(),
            vec![
                VoiceStreamClientEvent::Transcript {
                    text: "partial".to_string(),
                    is_final: true
                },
                VoiceStreamClientEvent::Finalized {
                    source: VoiceStreamFinalizeSource::SafetyTimeout
                }
            ]
        );

        let mut close = VoiceStreamClientState::new(false);
        close.on_open();
        close.on_server_message(VoiceStreamServerMessage::TranscriptText {
            text: "last".to_string(),
        });
        assert_eq!(
            close.on_close(1006, "network"),
            vec![
                VoiceStreamClientEvent::Transcript {
                    text: "last".to_string(),
                    is_final: true
                },
                VoiceStreamClientEvent::Error {
                    message: "Connection closed: code 1006 — network".to_string(),
                    fatal: false
                },
                VoiceStreamClientEvent::Closed
            ]
        );
    }

    #[test]
    fn voice_stream_client_state_handles_segments_nova3_and_errors() {
        let mut legacy = VoiceStreamClientState::new(false);
        legacy.on_open();
        legacy.on_server_message(VoiceStreamServerMessage::TranscriptText {
            text: "hello".to_string(),
        });
        assert_eq!(
            legacy.on_server_message(VoiceStreamServerMessage::TranscriptText {
                text: "new segment".to_string()
            }),
            vec![
                VoiceStreamClientEvent::Transcript {
                    text: "hello".to_string(),
                    is_final: true
                },
                VoiceStreamClientEvent::Transcript {
                    text: "new segment".to_string(),
                    is_final: false
                }
            ]
        );

        let mut nova3 = VoiceStreamClientState::new(true);
        nova3.on_open();
        nova3.on_server_message(VoiceStreamServerMessage::TranscriptText {
            text: "Hello?".to_string(),
        });
        assert_eq!(
            nova3.on_server_message(VoiceStreamServerMessage::TranscriptText {
                text: "Hello. Continue".to_string()
            }),
            vec![VoiceStreamClientEvent::Transcript {
                text: "Hello. Continue".to_string(),
                is_final: false
            }]
        );

        let mut errors = VoiceStreamClientState::new(false);
        errors.on_open();
        assert_eq!(
            errors.on_server_message(VoiceStreamServerMessage::TranscriptError {
                error_code: Some("bad_audio".to_string()),
                description: None
            }),
            vec![
                VoiceStreamClientEvent::StructuredError(VoiceStreamError {
                    code: "voice.stream.transcript_error".to_string(),
                    message_key: "voice.errors.stream".to_string(),
                    provider_code: Some("bad_audio".to_string()),
                    params: BTreeMap::from([
                        ("providerCode".to_string(), "bad_audio".to_string()),
                        ("reason".to_string(), "bad_audio".to_string()),
                    ]),
                    detail: "bad_audio".to_string(),
                    fatal: false,
                }),
                VoiceStreamClientEvent::Error {
                    message: "bad_audio".to_string(),
                    fatal: false,
                },
            ]
        );
        errors.finalize();
        assert!(
            !errors
                .on_server_message(VoiceStreamServerMessage::Error {
                    message: Some("ignored".to_string())
                })
                .is_empty()
        );
        assert_eq!(
            errors.on_upgrade_rejected(403),
            vec![
                VoiceStreamClientEvent::StructuredError(VoiceStreamError {
                    code: "voice.stream.upgrade_rejected".to_string(),
                    message_key: "voice.errors.streamUpgradeRejected".to_string(),
                    provider_code: None,
                    params: BTreeMap::from([("status".to_string(), "403".to_string())]),
                    detail: "HTTP 403".to_string(),
                    fatal: true,
                }),
                VoiceStreamClientEvent::Error {
                    message: "HTTP 403".to_string(),
                    fatal: true,
                },
            ]
        );
    }

    #[test]
    fn split_voice_identifier_matches_legacy_shapes() {
        assert_eq!(
            split_voice_identifier("feat/voice-keyterms"),
            vec!["feat", "voice", "keyterms"]
        );
        assert_eq!(
            split_voice_identifier("voiceStreamSTT"),
            vec!["voice", "Stream", "STT"]
        );
        assert_eq!(
            split_voice_identifier("src/services/voice_keyterms.test.ts"),
            vec!["src", "services", "voice", "keyterms", "test"]
        );
        assert!(split_voice_identifier("ui/id/ok").is_empty());
        assert!(
            split_voice_identifier("this_identifier_fragment_is_too_long")
                .contains(&"too".to_string())
        );
    }

    #[test]
    fn voice_keyterms_builds_legacy_contextual_terms() {
        let context = VoiceKeytermsContext::new()
            .with_project_root("D:\\Desktop\\PoemAI\\poemcli")
            .with_git_branch("feat/voice-keyterms")
            .with_recent_files([
                "src/services/voiceStreamSTT.ts",
                "crates/poem-voice/src/lib.rs",
                "README.md",
            ]);
        let terms = build_voice_keyterms(&context);

        assert_eq!(&terms[..VOICE_GLOBAL_KEYTERMS.len()], VOICE_GLOBAL_KEYTERMS);
        assert!(terms.contains(&"poemcli".to_string()));
        assert!(terms.contains(&"feat".to_string()));
        assert!(terms.contains(&"voice".to_string()));
        assert!(terms.contains(&"keyterms".to_string()));
        assert!(terms.contains(&"Stream".to_string()));
        assert!(terms.contains(&"STT".to_string()));
        assert!(terms.contains(&"lib".to_string()));
        assert!(terms.contains(&"README".to_string()));
        assert!(terms.len() <= VOICE_MAX_KEYTERMS);
    }

    #[test]
    fn voice_keyterms_deduplicates_and_caps_at_50() {
        let files = (0..80).map(|index| format!("recentFile{index}.ts"));
        let terms = build_voice_keyterms(
            &VoiceKeytermsContext::new()
                .with_project_root("worktree")
                .with_git_branch("worktree/feature")
                .with_recent_files(files),
        );

        assert_eq!(terms.len(), VOICE_MAX_KEYTERMS);
        assert_eq!(
            terms
                .iter()
                .filter(|term| term.as_str() == "worktree")
                .count(),
            1
        );
        assert!(terms.contains(&"feature".to_string()));
    }

    // --- 语音关键词库测试 ---

    #[test]
    fn keyword_library_defaults() {
        let lib = VoiceKeywordLibrary::with_defaults();
        assert!(lib.categories().contains(&"commands"));
        assert!(lib.categories().contains(&"system"));
    }

    #[test]
    fn keyword_library_build_detector() {
        let lib = VoiceKeywordLibrary::with_defaults();
        let detector = lib.build_detector();
        let result = detector.detect("help me");
        assert!(result.is_some());
    }

    #[test]
    fn keyword_library_custom() {
        let mut lib = VoiceKeywordLibrary::new();
        lib.add_category("custom");
        lib.add_keyword(
            "custom",
            VoiceKeyword {
                keyword: "deploy".to_string(),
                sensitivity: 0.9,
            },
        );
        let kws = lib.keywords_in_category("custom").unwrap();
        assert_eq!(kws.len(), 1);
        assert_eq!(kws[0].keyword, "deploy");
    }

    // --- STT/TTS 配置测试 ---

    #[test]
    fn stt_config_default() {
        let config = SttConfig::default();
        assert_eq!(config.provider, SttProviderType::Whisper);
        assert_eq!(config.language, "en-US");
        assert!(!config.streaming);
    }

    #[test]
    fn tts_config_default() {
        let config = TtsConfig::default();
        assert_eq!(config.provider, TtsProviderType::OpenAiTts);
        assert_eq!(config.voice_id, "alloy");
        assert!((config.speed - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn audio_format_variants() {
        assert_ne!(AudioFormat::Pcm16, AudioFormat::Mp3);
        assert_ne!(AudioFormat::Wav, AudioFormat::Ogg);
    }

    #[test]
    fn voice_error_has_stable_metadata() {
        let error = VoiceError::NetworkError("blocked".to_string());
        assert_eq!(error.code(), "voice.network");
        assert_eq!(error.message_key(), "voice.errors.network");
        assert_eq!(error.params().get("reason"), Some(&"blocked".to_string()));
        assert_eq!(error.detail(), "blocked");
    }
    #[test]
    fn voice_error_display() {
        let err = VoiceError::ProviderError("test".to_string());
        assert!(err.to_string().contains("提供者错误"));
    }

    #[test]
    fn stt_result_fields() {
        let result = SttResult {
            text: "hello".to_string(),
            confidence: 0.95,
            language: Some("en".to_string()),
            is_final: true,
            duration_ms: 100,
        };
        assert!(result.is_final);
        assert!((result.confidence - 0.95).abs() < f32::EPSILON);
    }

    #[test]
    fn real_voice_roundtrip_evidence_accepts_real_provider_trace() {
        let report = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap();

        assert_eq!(report.scenario, "voice_real_stt_tts_roundtrip");
        assert_eq!(report.stt_provider_name, "deepgram-nova3");
        assert_eq!(report.tts_provider_name, "openai-realtime-tts");
        assert_eq!(report.input_sample_count, 16000);
        assert_eq!(report.tts_audio_sample_count, 24000);
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_fake_provider_names() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=fake-offline-stt trace=1","audio_input_captured":true,"audio_input_device":"fixture.wav","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"fake-offline-stt","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"should fail"}"#,
        )
        .unwrap_err();

        assert!(
            error.detail().contains("evidence_issue=provider_not_real")
                || error
                    .detail()
                    .contains("evidence_issue=forbidden_substitute")
        );
    }

    #[test]
    fn real_voice_roundtrip_evidence_renderer_outputs_verifiable_json() {
        let json = render_real_voice_roundtrip_evidence_json(VoiceRealRoundtripEvidenceInput {
            run_id: "run-voice-real-1".to_string(),
            platform: "windows-x86_64".to_string(),
            rust_binary_sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            provider_injection_trace:
                "voice_stream runtime injected stt_provider=deepgram-nova3 trace=1".to_string(),
            audio_input_device: "Microphone Array".to_string(),
            audio_input_sample_count: 16_000,
            stt_provider_name: "deepgram-nova3".to_string(),
            recognized_text: "status".to_string(),
            stt_duration_ms: 51,
            tts_provider_name: "openai-realtime-tts".to_string(),
            tts_provider_injection_trace:
                "voice_service runtime injected tts_provider=openai-realtime-tts trace=1"
                    .to_string(),
            tts_audio_sample_count: 24_000,
            audio_output_device: "WASAPI loopback".to_string(),
            audio_output_probe: "pcm-energy-checksum:abc123".to_string(),
            diagnostics: "real provider injected and observed".to_string(),
        })
        .unwrap();
        let report = verify_real_voice_roundtrip_evidence_json(&json).unwrap();

        assert_eq!(report.run_id, "run-voice-real-1");
        assert_eq!(report.audio_output_probe, "pcm-energy-checksum:abc123");
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_short_binary_sha256() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"abc123","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("rust_binary_sha256"));
        assert!(error.to_string().contains("64"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_repeated_sha256_placeholder() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.detail().contains("evidence_issue=repeated_sha256"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_missing_tts_provider_trace() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"missing TTS trace should fail"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("tts_provider_injection_trace"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_fake_provenance_trace() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"fake offline provider trace","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("provider_injection_trace"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_shallow_output_probe() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"played successfully","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("audio_output_probe"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_device_only_output_probe() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"WASAPI output","audio_output_probe":"WASAPI device opened","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("audio_output_probe"));
    }

    #[test]
    fn real_voice_roundtrip_evidence_rejects_unbound_provider_provenance() {
        let error = verify_real_voice_roundtrip_evidence_json(
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected provider trace only","audio_input_captured":true,"audio_input_device":"Microphone Array","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":42,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":24000,"audio_output_verified":true,"audio_output_device":"Loopback output","audio_output_probe":"pcm-energy-checksum:abc123","diagnostics":"real STT/TTS provider roundtrip completed"}"#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("provider_injection_trace"));
    }

    #[test]
    fn real_voice_roundtrip_blocked_report_is_not_success_evidence() {
        let json = render_real_voice_roundtrip_blocked_report_json(
            "run-blocked",
            "windows-x86_64",
            vec!["POEM_VOICE_E2E_STT_PROVIDER_NAME".to_string()],
            "provider credential unavailable",
        );
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(verify_real_voice_roundtrip_evidence_json(&json).is_err());
    }

    #[test]
    fn real_voice_roundtrip_template_is_rejected() {
        let json = render_real_voice_roundtrip_evidence_template_json();

        assert!(verify_real_voice_roundtrip_evidence_json(&json).is_err());
        assert!(json.contains(r#""template":true"#) || json.contains(r#""template": true"#));
    }
}
