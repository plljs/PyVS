//! 语音模式命令。

use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_bool_field;
use poem_i18n::{t, t_with_params};
use poem_voice::{
    DeepgramSttProvider, LinuxAudioEnvironment, OpenAiTtsProvider, RecordingDependencyContext,
    RecordingPlatform, VoiceConfig, VoiceMode, VoicePackageManager, VoiceService,
    check_recording_availability, check_voice_dependencies,
};
use std::path::PathBuf;
use std::process::Command;

/// 创建配置了真实 provider 的 VoiceService（当环境变量有 API key 时）。
///
/// 整合 poem-voice 的具体 STT/TTS 提供者，避免"提供者实现存在但从未被接入"。
fn create_voice_service_with_providers(context: &CliContext) -> VoiceService {
    let config = VoiceConfig {
        mode: if current_voice_enabled(context) {
            VoiceMode::FullDuplex
        } else {
            VoiceMode::Off
        },
        ..VoiceConfig::default()
    };
    let mut service = VoiceService::new(config);
    let network_guard = crate::runtime::model_api_network_guard(context);

    // 从环境变量读取 Deepgram STT API key
    if let Ok(api_key) = std::env::var("DEEPGRAM_API_KEY") {
        if !api_key.trim().is_empty() {
            let provider = DeepgramSttProvider::with_api_key(&api_key)
                .with_network_guard(network_guard.clone());
            service.set_stt_provider(Box::new(provider));
        }
    }

    // 从环境变量读取 OpenAI TTS API key
    if let Ok(api_key) = std::env::var("OPENAI_API_KEY") {
        if !api_key.trim().is_empty() {
            let provider =
                OpenAiTtsProvider::with_api_key(&api_key).with_network_guard(network_guard.clone());
            service.set_tts_provider(Box::new(provider));
        }
    }

    service
}

/// 渲染语音模式命令输出。
///
/// `context` 是 CLI 上下文，当前只用于保留与其他命令一致的签名；`toggle` 是可选开关值。
/// 返回值报告可验证的 Rust 语音服务模式和 provider 配置状态。旧版 TS `/voice`
/// 会执行 OAuth、voice stream、录音依赖和麦克风权限预检，并持久化 userSettings。
/// Rust CLI 当前没有开启所需的 app/runtime pipeline；关闭分支在旧 TS 中只写
/// `userSettings.voiceEnabled=false`，因此可以在确认当前已启用时真实持久化。
pub fn render_voice(context: &mut CliContext, toggle: Option<&str>) -> Result<String, CliError> {
    let service = create_voice_service_with_providers(context);
    match toggle.unwrap_or("toggle") {
        "toggle" => {
            if current_voice_enabled(context) {
                render_voice_off(context)
            } else {
                render_voice_on(context, &SystemVoicePreflight)
            }
        }
        "status" => Ok(render_voice_service_status(context, &service, "status")),
        "commands" | "command" => Ok(render_voice_commands(&service)),
        "smoke" => Err(CliError::from(poem_voice::VoiceError::ConfigError(t(
            "cli.voice.smokeNotUserCommand",
        )))),
        "off" | "false" | "0" => render_voice_off(context),
        "on" | "true" | "1" => render_voice_on(context, &SystemVoicePreflight),
        other => Err(CliError::from(poem_voice::VoiceError::ConfigError(
            t_with_params("cli.voice.unknownOperation", &[("operation", other)]),
        ))),
    }
}

trait VoicePreflight {
    fn inspect(&self, context: &CliContext) -> VoicePreflightReport;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VoicePreflightReport {
    growthbook_enabled: bool,
    oauth_available: bool,
    voice_stream_available: bool,
    microphone_permission_granted: bool,
    dependency_context: RecordingDependencyContext,
}

struct SystemVoicePreflight;

impl VoicePreflight for SystemVoicePreflight {
    fn inspect(&self, context: &CliContext) -> VoicePreflightReport {
        VoicePreflightReport {
            growthbook_enabled: env_bool("POEM_VOICE_MODE_ENABLED")
                || config_bool(context, "voice.growthbookEnabled"),
            oauth_available: std::env::var_os("POEM_VOICE_OAUTH_ACCESS_TOKEN").is_some()
                || context
                    .config
                    .get("voice.oauthAccessToken")
                    .is_some_and(|value| !value.trim().is_empty()),
            voice_stream_available: env_bool("POEM_VOICE_STREAM_AVAILABLE")
                || config_bool(context, "voice.voiceStreamAvailable"),
            microphone_permission_granted: env_bool("POEM_VOICE_MIC_PERMISSION_GRANTED")
                || config_bool(context, "voice.microphonePermissionGranted"),
            dependency_context: system_recording_dependency_context(),
        }
    }
}

fn render_voice_on(
    context: &mut CliContext,
    preflight: &dyn VoicePreflight,
) -> Result<String, CliError> {
    let report = preflight.inspect(context);
    if !report.oauth_available {
        return Err(CliError::from(poem_voice::VoiceError::ConfigError(
            render_voice_requires_login(),
        )));
    }
    if !report.growthbook_enabled {
        return Err(CliError::from(poem_voice::VoiceError::Unsupported(
            render_voice_mode_not_available(),
        )));
    }

    let recording = check_recording_availability(report.dependency_context);
    let dependencies = check_voice_dependencies(report.dependency_context);
    let settings_path = writable_user_settings_path(context);
    let mut blockers = Vec::new();
    if !recording.available {
        blockers.push(format!(
            "recording_unavailable:{}",
            recording.reason.as_deref().unwrap_or("unknown")
        ));
    }
    if !dependencies.available {
        blockers.push(format!(
            "dependencies_missing:{}",
            dependencies.missing.join(",")
        ));
    }
    if !report.voice_stream_available {
        blockers.push("voice_stream_unavailable".to_string());
    }
    if !report.microphone_permission_granted {
        blockers.push("microphone_permission_unverified".to_string());
    }
    if settings_path.is_none() {
        blockers.push("missing_writable_user_settings".to_string());
    }
    if !blockers.is_empty() {
        return Err(CliError::from(poem_voice::VoiceError::ConfigError(
            render_voice_on_blocked(&report, &recording, &dependencies, &blockers),
        )));
    }
    let Some(settings_path) = settings_path else {
        return Err(CliError::from(poem_voice::VoiceError::ConfigError(t(
            "cli.voice.settingsUnavailableAfterPreflight",
        ))));
    };
    persist_legacy_bool_field(&settings_path, "voiceEnabled", true)
        .map_err(|error| CliError::from(poem_voice::VoiceError::ConfigError(error.to_string())))?;
    context.runtime_config.project.voice_enabled = Some(true);
    context
        .config
        .insert("voiceEnabled".to_string(), "true".to_string());
    Ok(format!(
        "Voice mode enabled.\nconfig_persisted=true\nconfig_path={}\nrecording_backend={}\nvoice_stream=available\nmicrophone=permission-granted",
        settings_path.display(),
        recording
            .backend
            .map(|backend| format!("{backend:?}"))
            .unwrap_or_else(|| "<none>".to_string())
    ))
}

fn render_voice_on_blocked(
    report: &VoicePreflightReport,
    recording: &poem_voice::RecordingAvailability,
    dependencies: &poem_voice::VoiceDependencyCheck,
    blockers: &[String],
) -> String {
    [
        "voice: inactive".to_string(),
        "action=on".to_string(),
        "mode=off".to_string(),
        format!("growthbook_enabled={}", report.growthbook_enabled),
        format!("oauth_available={}", report.oauth_available),
        format!("voice_stream_available={}", report.voice_stream_available),
        format!("recording_available={}", recording.available),
        format!(
            "recording_backend={}",
            recording
                .backend
                .map(|backend| format!("{backend:?}"))
                .unwrap_or_else(|| "<none>".to_string())
        ),
        format!("dependencies_available={}", dependencies.available),
        format!(
            "install_command={}",
            dependencies
                .install_command
                .as_deref()
                .or(recording.install_command.as_deref())
                .unwrap_or("<none>")
        ),
        format!(
            "microphone_permission_granted={}",
            report.microphone_permission_granted
        ),
        "config_persisted=false".to_string(),
        format!("blockers={}", blockers.join("|")),
        "reason=/voice on follows TS preflight and will not persist voiceEnabled=true until OAuth, voice_stream, recording dependencies, microphone permission, and userSettings persistence are all verified".to_string(),
    ]
    .join("\n")
}

fn render_voice_requires_login() -> String {
    "voice: inactive\naction=on\nmode=off\nconfig_persisted=false\nreason=messages.voiceRequiresLogin".to_string()
}

fn render_voice_mode_not_available() -> String {
    "voice: inactive\naction=on\nmode=off\nconfig_persisted=false\nreason=messages.voiceModeNotAvailable".to_string()
}

fn render_voice_off(context: &mut CliContext) -> Result<String, CliError> {
    if !current_voice_enabled(context) {
        return Ok(render_voice_already_off());
    }

    let settings_path = writable_user_settings_path(context).ok_or_else(|| {
        CliError::from(poem_voice::VoiceError::ConfigError(t(
            "cli.voice.offRequiresWritableSettings",
        )))
    })?;
    persist_legacy_bool_field(&settings_path, "voiceEnabled", false)
        .map_err(|error| CliError::from(poem_voice::VoiceError::ConfigError(error.to_string())))?;
    context.runtime_config.project.voice_enabled = None;
    context
        .config
        .insert("voiceEnabled".to_string(), "false".to_string());

    Ok(format!(
        "Voice mode disabled.\nconfig_persisted=true\nconfig_path={}",
        settings_path.display()
    ))
}

fn render_voice_already_off() -> String {
    [
        "voice: inactive".to_string(),
        "action=off".to_string(),
        "mode=off".to_string(),
        "changed=false".to_string(),
        "config_persisted=false".to_string(),
        format!("reason={}", t("cli.voice.alreadyOff")),
    ]
    .join("\n")
}

fn current_voice_enabled(context: &CliContext) -> bool {
    context
        .runtime_config
        .project
        .voice_enabled
        .unwrap_or_else(|| {
            context
                .config
                .get("voiceEnabled")
                .is_some_and(|value| matches!(value.as_str(), "true" | "1" | "yes" | "on"))
        })
}

fn system_recording_dependency_context() -> RecordingDependencyContext {
    let platform = current_recording_platform();
    RecordingDependencyContext {
        platform,
        linux_environment: if is_wsl() {
            LinuxAudioEnvironment::Wsl
        } else {
            LinuxAudioEnvironment::Native
        },
        remote_environment: std::env::var_os("SSH_CONNECTION").is_some()
            || std::env::var_os("CODESPACES").is_some()
            || std::env::var_os("REMOTE_CONTAINERS").is_some(),
        native_audio_available: env_bool("POEM_VOICE_NATIVE_AUDIO_AVAILABLE"),
        linux_has_alsa_cards: std::path::Path::new("/proc/asound/cards").exists(),
        has_arecord: command_available("arecord"),
        arecord_probe_ok: command_status_ok("arecord", &["-l"]),
        has_rec: command_available("rec"),
        package_manager: detect_package_manager(),
    }
}

fn current_recording_platform() -> RecordingPlatform {
    if cfg!(target_os = "windows") {
        RecordingPlatform::Windows
    } else if cfg!(target_os = "macos") {
        RecordingPlatform::Macos
    } else if cfg!(target_os = "linux") {
        RecordingPlatform::Linux
    } else {
        RecordingPlatform::Other
    }
}

fn detect_package_manager() -> Option<VoicePackageManager> {
    if command_available("brew") {
        Some(VoicePackageManager::Homebrew)
    } else if command_available("apt-get") {
        Some(VoicePackageManager::AptGet)
    } else if command_available("dnf") {
        Some(VoicePackageManager::Dnf)
    } else if command_available("pacman") {
        Some(VoicePackageManager::Pacman)
    } else {
        None
    }
}

fn command_available(program: &str) -> bool {
    command_status_ok(program, &["--version"])
}

fn command_status_ok(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn env_bool(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

fn config_bool(context: &CliContext, key: &str) -> bool {
    context
        .config
        .get(key)
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/version")
            .map(|text| text.to_ascii_lowercase().contains("microsoft"))
            .unwrap_or(false)
}

fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| {
            std::env::var_os("POEM_CONFIG_DIR")
                .map(PathBuf::from)
                .map(|dir| dir.join("settings.json"))
        })
}

/// 渲染语音服务状态。
///
/// `service` 是已经按 CLI 操作切换过模式的语音服务；`action` 是用户请求动作。
/// 输出不报告 active 设备，只报告 provider 注入状态和模式能力边界。
fn render_voice_service_status(
    context: &CliContext,
    service: &VoiceService,
    action: &str,
) -> String {
    let mode = service.config().mode;
    let status = if service.is_enabled() {
        "configured-mode"
    } else {
        "inactive"
    };
    let settings_path = writable_user_settings_path(context);
    format!(
        "voice: {}\naction={}\nmode={}\nrecording_supported={}\nplayback_supported={}\nstt_provider={}\ntts_provider={}\ncommands={}\npersistence={}\nsettings_path={}\nreason={}",
        status,
        action,
        voice_mode_label(mode),
        mode.supports_recording(),
        mode.supports_playback(),
        provider_label(service.has_stt_provider()),
        provider_label(service.has_tts_provider()),
        service.commands().len(),
        if settings_path.is_some() {
            "available"
        } else {
            "unavailable"
        },
        settings_path
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<none>".to_string()),
        t("voice.reasonProviderIntegration")
    )
}

/// 渲染默认语音命令表。
fn render_voice_commands(service: &VoiceService) -> String {
    let mut lines = Vec::new();
    lines.push("voice: commands".to_string());
    for command in service.commands() {
        lines.push(format!(
            "voice_command spoken={} command={} description={}",
            command.spoken, command.command, command.description
        ));
    }
    lines.push("persistence=unavailable".to_string());
    lines.push(format!("reason={}", t("voice.reasonCommandsOnly")));
    lines.join("\n")
}

/// 返回语音模式稳定标签。
fn voice_mode_label(mode: VoiceMode) -> &'static str {
    match mode {
        VoiceMode::Off => "off",
        VoiceMode::SttOnly => "stt-only",
        VoiceMode::TtsOnly => "tts-only",
        VoiceMode::FullDuplex => "full-duplex",
    }
}

/// 返回 provider 状态标签。
fn provider_label(configured: bool) -> &'static str {
    if configured {
        "configured"
    } else {
        "unconfigured"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestVoicePreflight {
        report: VoicePreflightReport,
    }

    impl VoicePreflight for TestVoicePreflight {
        fn inspect(&self, _context: &CliContext) -> VoicePreflightReport {
            self.report.clone()
        }
    }

    #[test]
    fn voice_default_toggle_on_fails_closed_without_runtime_preflight_like_ts() {
        let mut context = CliContext::snapshot();
        let error = render_voice(&mut context, None).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("action=on"));
        assert!(output.contains("config_persisted=false"));
        assert!(output.contains("reason=messages.voiceRequiresLogin"));
        assert!(!output.contains("voice_mode_feature_disabled"));
    }

    #[test]
    fn voice_status_reports_service_audit() {
        let mut context = CliContext::snapshot();
        let output = render_voice(&mut context, Some("status")).unwrap();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("action=status"));
        assert!(output.contains("mode=off"));
        assert!(output.contains("stt_provider=unconfigured"));
    }

    #[test]
    fn voice_default_toggle_off_persists_false_when_currently_enabled_like_ts() {
        let dir = temp_dir("poem-cli-voice-default-off");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"voiceEnabled":true,"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context
            .config
            .insert("voiceEnabled".to_string(), "true".to_string());

        let output = render_voice(&mut context, None).unwrap();

        assert!(output.contains("Voice mode disabled."));
        assert!(output.contains("config_persisted=true"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["voiceEnabled"], false);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn voice_disable_when_not_enabled_is_noop_with_correct_action() {
        let mut context = CliContext::snapshot();
        let output = render_voice(&mut context, Some("off")).unwrap();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("action=off"));
        assert!(output.contains("mode=off"));
        assert!(output.contains("changed=false"));
        assert!(output.contains("config_persisted=false"));
        assert_eq!(context.runtime_config.project.voice_enabled, None);
        assert!(!output.contains("action=on"));
    }

    #[test]
    fn voice_disable_persists_false_when_currently_enabled_like_ts() {
        let dir = temp_dir("poem-cli-voice-off");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"voiceEnabled":true,"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context
            .config
            .insert("voiceEnabled".to_string(), "true".to_string());

        let output = render_voice(&mut context, Some("off")).unwrap();

        assert!(output.contains("Voice mode disabled."));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("voiceEnabled").map(String::as_str),
            Some("false")
        );
        assert_eq!(context.runtime_config.project.voice_enabled, None);
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["voiceEnabled"], false);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn voice_enable_fails_closed_without_runtime_preflight_like_ts() {
        let mut context = CliContext::snapshot();
        let error = render_voice(&mut context, Some("on")).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("mode=off"));
        assert!(output.contains("config_persisted=false"));
        assert!(output.contains("reason=messages.voiceRequiresLogin"));
        assert!(!output.contains("voice_stream_unavailable"));
        assert!(!output.contains("microphone_permission_unverified"));
    }

    #[test]
    fn voice_enable_ignores_config_injected_fake_ready_state() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("voice.oauthAccessToken".to_string(), "token".to_string());
        context
            .config
            .insert("voice.runtimeReady".to_string(), "true".to_string());
        let error = render_voice(&mut context, Some("on")).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("mode=off"));
        assert!(output.contains("config_persisted=false"));
        assert!(output.contains("reason=messages.voiceModeNotAvailable"));
    }

    #[test]
    fn voice_enable_reports_kill_switch_before_runtime_blockers() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("voice.oauthAccessToken".to_string(), "token".to_string());
        context
            .config
            .insert("voice.growthbookEnabled".to_string(), "false".to_string());
        let error = render_voice(&mut context, Some("on")).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("voice: inactive"));
        assert!(output.contains("reason=messages.voiceModeNotAvailable"));
        assert!(!output.contains("missing_poemai_oauth"));
        assert!(!output.contains("voice_stream_unavailable"));
    }

    #[test]
    fn voice_enable_persists_true_only_after_full_preflight() {
        let dir = temp_dir("poem-cli-voice-on");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        let preflight = TestVoicePreflight {
            report: VoicePreflightReport {
                growthbook_enabled: true,
                oauth_available: true,
                voice_stream_available: true,
                microphone_permission_granted: true,
                dependency_context: RecordingDependencyContext {
                    platform: RecordingPlatform::Macos,
                    has_rec: true,
                    ..RecordingDependencyContext::default()
                },
            },
        };

        let output = render_voice_on(&mut context, &preflight).unwrap();

        assert!(output.contains("Voice mode enabled."));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("voiceEnabled").map(String::as_str),
            Some("true")
        );
        assert_eq!(context.runtime_config.project.voice_enabled, Some(true));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["voiceEnabled"], true);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn voice_enable_does_not_persist_when_microphone_permission_missing() {
        let dir = temp_dir("poem-cli-voice-on-blocked");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"language":"zh"}"#).unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        let preflight = TestVoicePreflight {
            report: VoicePreflightReport {
                growthbook_enabled: true,
                oauth_available: true,
                voice_stream_available: true,
                microphone_permission_granted: false,
                dependency_context: RecordingDependencyContext {
                    platform: RecordingPlatform::Macos,
                    has_rec: true,
                    ..RecordingDependencyContext::default()
                },
            },
        };

        let error = render_voice_on(&mut context, &preflight).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("microphone_permission_unverified")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("voiceEnabled").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn voice_commands_renders_default_command_map() {
        let mut context = CliContext::snapshot();
        let output = render_voice(&mut context, Some("commands")).unwrap();
        assert!(output.contains("voice: commands"));
        assert!(output.contains("voice_command spoken=help command=/help"));
        assert!(output.contains("voice_command spoken=voice off command=/voice off"));
        assert!(output.contains("persistence=unavailable"));
    }

    #[test]
    fn voice_smoke_is_not_exposed_as_fake_user_command() {
        let mut context = CliContext::snapshot();
        let error = render_voice(&mut context, Some("smoke")).unwrap_err();
        assert!(matches!(
            error,
            CliError::Voice { .. } | CliError::Config { .. }
        ));
        assert!(error.to_string().contains("fake offline providers"));
    }

    fn context_with_user_settings_path(settings_path: &std::path::Path) -> CliContext {
        use poem_config::{
            ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
        };

        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.to_path_buf()),
            )],
        );
        context
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
