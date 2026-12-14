//! Buddy 桌面通知外部 E2E 证据契约。
//!
//! 本模块只校验真实外部验收环境生成的结构化证据。它不会调用或模拟 OS 通知 API，
//! 也不会把本地状态机测试转换为桌面通知成功。

use std::path::Path;
use std::process::Command;

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};

/// Buddy 桌面通知外部 E2E 场景名称。
pub const BUDDY_DESKTOP_NOTIFICATION_SCENARIO: &str = "buddy_desktop_notification_loop";

/// Buddy 桌面通知外部 E2E 通过 marker。
pub const BUDDY_DESKTOP_NOTIFICATION_MARKER: &str = "notification_loop=ok";

/// Buddy 桌面通知外部 E2E strict runner 名称。
pub const BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER: &str =
    "poem-buddy-desktop-notification-probe";

/// Buddy 桌面通知外部 E2E strict runner 契约版本。
pub const BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER_VERSION: &str = "1";

/// 已校验的 Buddy 桌面通知证据摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotificationEvidenceSummary {
    /// 真实运行 ID。
    pub run_id: String,
    /// 平台标识。
    pub platform: String,
    /// 桌面通知后端名称。
    pub backend_name: String,
    /// 真实通知 ID。
    pub notification_id: String,
    /// 投递探针名称。
    pub delivery_probe: String,
    /// 回调或确认来源。
    pub callback_source: String,
}

/// Buddy 桌面通知外部执行器使用的环境变量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopNotificationProbeEnv {
    /// 真实运行 ID。
    pub run_id: &'static str,
    /// Rust 二进制 SHA-256。
    pub rust_binary_sha256: &'static str,
    /// 桌面通知后端名称。
    pub backend_name: &'static str,
    /// 本轮通知 ID。
    pub notification_id: &'static str,
    /// 真实投递命令。
    pub deliver_command: &'static str,
    /// 回调或确认探针命令。
    pub callback_command: &'static str,
    /// 状态恢复探针命令。
    pub state_restore_command: &'static str,
}

impl DesktopNotificationProbeEnv {
    /// 返回稳定的默认环境变量名。
    pub const fn default() -> Self {
        Self {
            run_id: "POEM_BUDDY_NOTIFICATION_RUN_ID",
            rust_binary_sha256: "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256",
            backend_name: "POEM_BUDDY_NOTIFICATION_BACKEND_NAME",
            notification_id: "POEM_BUDDY_NOTIFICATION_ID",
            deliver_command: "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND",
            callback_command: "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND",
            state_restore_command: "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND",
        }
    }
}

/// Buddy 桌面通知外部执行器配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotificationProbeConfig {
    /// 真实运行 ID。
    pub run_id: String,
    /// 平台标识。
    pub platform: String,
    /// Rust 二进制 SHA-256。
    pub rust_binary_sha256: String,
    /// 桌面通知后端名称。
    pub backend_name: String,
    /// 本轮通知 ID。
    pub notification_id: String,
    /// 触发真实 OS 桌面通知的命令。
    pub deliver_command: String,
    /// 观察 click/activate/action/ack/timeout watcher 等回调或确认的命令。
    pub callback_command: String,
    /// 证明 Buddy 状态恢复引用同一通知 ID 的命令。
    pub state_restore_command: String,
}

/// Buddy 桌面通知外部执行器失败诊断。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopNotificationProbeBlockedReport {
    /// 场景名称。
    pub scenario: &'static str,
    /// 机器可读阻塞原因。
    pub blocked: bool,
    /// 平台标识。
    pub platform: String,
    /// 缺失或失败的 gate。
    pub blockers: Vec<String>,
    /// 外部执行器需要的环境变量。
    pub required_env: Vec<&'static str>,
    /// 真实验收所需 marker。
    pub marker: &'static str,
    /// 当前平台的探针计划。该字段帮助 CI 或人工验收环境补齐真实 OS 通知 runner。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_probe_plan: Option<DesktopNotificationProbePlan>,
}

/// Buddy 桌面通知外部探针计划。
///
/// 计划文件不是通过证据。它只描述当前平台上可以怎样构造真实 OS 通知投递、回调和状态
/// 恢复探针，并列出仍然阻塞最终 E2E 的 gate。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopNotificationProbePlan {
    /// 场景名称。
    pub scenario: &'static str,
    /// 平台标识。
    pub platform: String,
    /// 是否已经具备完整外部 runner 环境变量。
    pub ready: bool,
    /// 当前平台可考虑的真实通知后端。
    pub backend_candidates: Vec<DesktopNotificationBackendCandidate>,
    /// 建议设置的环境变量和值或模板。
    pub recommended_env: Vec<DesktopNotificationProbeEnvHint>,
    /// 仍然阻塞真实验收的 gate。
    pub blocked_gates: Vec<String>,
    /// 明确禁止的替代方案。
    pub forbidden_substitutes: Vec<&'static str>,
    /// 诊断说明。
    pub diagnostics: Vec<String>,
}

/// 当前平台的通知后端候选。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopNotificationBackendCandidate {
    /// 后端名称。
    pub name: String,
    /// 当前进程能否探测到后端所需的基础命令或平台能力。
    pub detected: bool,
    /// 投递能力说明。
    pub delivery_capability: String,
    /// 回调或确认捕获能力说明。
    pub callback_capability: String,
    /// 状态恢复能力说明。
    pub state_restore_capability: String,
    /// 建议的投递探针命令模板。
    pub deliver_command_template: String,
    /// 建议的回调探针命令模板。
    pub callback_command_template: String,
    /// 建议的状态恢复探针命令模板。
    pub state_restore_command_template: String,
    /// 候选后端无法自动完成验收的原因。
    pub blockers: Vec<String>,
}

/// 建议设置的环境变量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopNotificationProbeEnvHint {
    /// 环境变量名。
    pub name: &'static str,
    /// 当前环境中是否已经设置了非空值。
    pub present: bool,
    /// 当前值，敏感命令只暴露“已设置”摘要。
    pub value_hint: String,
}

/// Windows Toast 真实外部 runner kit。
///
/// 该 kit 只生成可在验收机上执行的 PowerShell 脚本和机器契约。脚本会真实调用
/// BurntToast 投递通知，但回调和状态恢复仍必须由外部 watcher/probe 写入 proof JSON；
/// 缺少 proof 时脚本会 fail-closed。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowsToastRunnerKit {
    /// 场景名称。
    pub scenario: &'static str,
    /// 后端名称。
    pub backend: &'static str,
    /// kit 版本。
    pub version: &'static str,
    /// 真实投递脚本文件名。
    pub deliver_script: &'static str,
    /// 回调 proof 校验脚本文件名。
    pub callback_script: &'static str,
    /// 状态恢复 proof 校验脚本文件名。
    pub state_restore_script: &'static str,
    /// env 模板文件名。
    pub env_template: &'static str,
    /// 回调 proof schema 文件名。
    pub callback_proof_schema: &'static str,
    /// 状态恢复 proof schema 文件名。
    pub state_restore_proof_schema: &'static str,
    /// required env。
    pub required_env: Vec<&'static str>,
    /// proof env。
    pub proof_env: Vec<&'static str>,
    /// 机器 gate。
    pub machine_gates: Vec<&'static str>,
    /// 三段 probe 输出必须携带的角色 token。
    pub role_output_tokens: Vec<&'static str>,
    /// 明确禁止替代方案。
    pub forbidden_substitutes: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProbeCommandResult {
    label: &'static str,
    stdout: String,
    stderr: String,
    success: bool,
    code: Option<i32>,
}

impl DesktopNotificationEvidenceSummary {
    /// 渲染稳定的单行诊断摘要。
    pub fn render(&self) -> String {
        format!(
            "desktop_notification_evidence=ok run_id={} platform={} backend={} notification_id={} delivery_probe={} callback_source={}",
            self.run_id,
            self.platform,
            self.backend_name,
            self.notification_id,
            self.delivery_probe,
            self.callback_source
        )
    }
}

#[derive(Debug, Deserialize)]
struct DesktopNotificationEvidence {
    #[serde(default)]
    template: bool,
    scenario: String,
    marker: String,
    run_id: String,
    evidence_runner: String,
    evidence_runner_version: String,
    platform: String,
    rust_binary_sha256: String,
    desktop_notification_backend: bool,
    desktop_notification_backend_name: String,
    notification_delivered: bool,
    notification_id: String,
    callback_or_ack_received: bool,
    state_restored: bool,
    delivery_probe: String,
    callback_source: String,
    state_restored_notification_id: String,
    #[serde(default)]
    delivered_event: Option<NotificationEventEvidence>,
    #[serde(default)]
    callback_event: Option<NotificationEventEvidence>,
    #[serde(default)]
    state_snapshot: Option<NotificationStateSnapshotEvidence>,
    #[serde(default)]
    diagnostics: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct NotificationEventEvidence {
    notification_id: String,
    probe: String,
}

#[derive(Debug, Deserialize)]
struct NotificationStateSnapshotEvidence {
    notification_id: String,
    restored: bool,
    probe: String,
}

/// 校验 Buddy 桌面通知外部 E2E 证据 JSON 文本。
///
/// `expected_scenario` 和 `expected_marker` 来自外部迁移契约。证据必须来自真实通知后端：
/// 它要同时证明投递、回调/确认和状态恢复，并且这三段链路必须引用同一个
/// `notification_id`。
pub fn verify_desktop_notification_evidence_json(
    text: &str,
    expected_scenario: &str,
    expected_marker: &str,
) -> Result<DesktopNotificationEvidenceSummary, String> {
    let evidence: DesktopNotificationEvidence = serde_json::from_str(text).map_err(|error| {
        t_with_params(
            "buddy.notification.invalid_json",
            &[("error", &error.to_string())],
        )
    })?;
    verify_desktop_notification_evidence(evidence, expected_scenario, expected_marker)
}

fn verify_desktop_notification_evidence(
    evidence: DesktopNotificationEvidence,
    expected_scenario: &str,
    expected_marker: &str,
) -> Result<DesktopNotificationEvidenceSummary, String> {
    if evidence.template {
        return Err(t("buddy.notification.template_not_filled"));
    }
    require_equal("scenario", &evidence.scenario, expected_scenario)?;
    require_equal("marker", &evidence.marker, expected_marker)?;
    require_non_empty("run_id", &evidence.run_id)?;
    require_not_placeholder("run_id", &evidence.run_id)?;
    require_equal(
        "evidence_runner",
        &evidence.evidence_runner,
        BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER,
    )?;
    require_equal(
        "evidence_runner_version",
        &evidence.evidence_runner_version,
        BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER_VERSION,
    )?;
    require_non_empty("platform", &evidence.platform)?;
    require_not_placeholder("platform", &evidence.platform)?;
    require_non_empty("rust_binary_sha256", &evidence.rust_binary_sha256)?;
    require_sha256("rust_binary_sha256", &evidence.rust_binary_sha256)?;
    require_true(
        "desktop_notification_backend",
        evidence.desktop_notification_backend,
    )?;
    require_non_empty(
        "desktop_notification_backend_name",
        &evidence.desktop_notification_backend_name,
    )?;
    require_not_placeholder(
        "desktop_notification_backend_name",
        &evidence.desktop_notification_backend_name,
    )?;
    require_true("notification_delivered", evidence.notification_delivered)?;
    require_non_empty("notification_id", &evidence.notification_id)?;
    require_not_placeholder("notification_id", &evidence.notification_id)?;
    require_true(
        "callback_or_ack_received",
        evidence.callback_or_ack_received,
    )?;
    require_true("state_restored", evidence.state_restored)?;
    require_non_empty("delivery_probe", &evidence.delivery_probe)?;
    require_not_placeholder("delivery_probe", &evidence.delivery_probe)?;
    require_not_forbidden_probe_claim("delivery_probe", &evidence.delivery_probe)?;
    require_role_summary(
        "delivery_probe",
        &evidence.delivery_probe,
        ProbeRole::Delivery,
    )?;
    require_non_empty("callback_source", &evidence.callback_source)?;
    require_not_placeholder("callback_source", &evidence.callback_source)?;
    require_not_forbidden_probe_claim("callback_source", &evidence.callback_source)?;
    require_role_summary(
        "callback_source",
        &evidence.callback_source,
        ProbeRole::Callback,
    )?;
    require_equal(
        "state_restored_notification_id",
        &evidence.state_restored_notification_id,
        &evidence.notification_id,
    )?;

    let delivered_event = evidence
        .delivered_event
        .ok_or_else(|| t("buddy.notification.missing_delivered_event"))?;
    require_equal(
        "delivered_event.notification_id",
        &delivered_event.notification_id,
        &evidence.notification_id,
    )?;
    require_non_empty("delivered_event.probe", &delivered_event.probe)?;
    require_not_placeholder("delivered_event.probe", &delivered_event.probe)?;
    require_not_forbidden_probe_claim("delivered_event.probe", &delivered_event.probe)?;
    require_role_summary(
        "delivered_event.probe",
        &delivered_event.probe,
        ProbeRole::Delivery,
    )?;

    let callback_event = evidence
        .callback_event
        .ok_or_else(|| t("buddy.notification.missing_callback_event"))?;
    require_equal(
        "callback_event.notification_id",
        &callback_event.notification_id,
        &evidence.notification_id,
    )?;
    require_non_empty("callback_event.probe", &callback_event.probe)?;
    require_not_placeholder("callback_event.probe", &callback_event.probe)?;
    require_not_forbidden_probe_claim("callback_event.probe", &callback_event.probe)?;
    require_role_summary(
        "callback_event.probe",
        &callback_event.probe,
        ProbeRole::Callback,
    )?;

    let state_snapshot = evidence
        .state_snapshot
        .ok_or_else(|| t("buddy.notification.missing_state_snapshot"))?;
    require_equal(
        "state_snapshot.notification_id",
        &state_snapshot.notification_id,
        &evidence.notification_id,
    )?;
    require_true("state_snapshot.restored", state_snapshot.restored)?;
    require_non_empty("state_snapshot.probe", &state_snapshot.probe)?;
    require_not_placeholder("state_snapshot.probe", &state_snapshot.probe)?;
    require_not_forbidden_probe_claim("state_snapshot.probe", &state_snapshot.probe)?;
    require_role_summary(
        "state_snapshot.probe",
        &state_snapshot.probe,
        ProbeRole::StateRestore,
    )?;
    if evidence.diagnostics.is_empty() {
        return Err(t("buddy.notification.missing_diagnostics"));
    }
    for (index, item) in evidence.diagnostics.iter().enumerate() {
        require_non_empty(&format!("diagnostics[{index}]"), item)?;
        require_not_forbidden_probe_claim(&format!("diagnostics[{index}]"), item)?;
    }

    Ok(DesktopNotificationEvidenceSummary {
        run_id: evidence.run_id,
        platform: evidence.platform,
        backend_name: evidence.desktop_notification_backend_name,
        notification_id: evidence.notification_id,
        delivery_probe: evidence.delivery_probe,
        callback_source: evidence.callback_source,
    })
}

fn require_non_empty(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(t_with_params(
            "buddy.notification.missing_nonempty_field",
            &[("field", field)],
        ));
    }
    Ok(())
}

fn require_not_placeholder(field: &str, value: &str) -> Result<(), String> {
    let lowered = value.to_ascii_lowercase();
    let forbidden = [
        "填入",
        "<",
        ">",
        "not-a-real",
        "schema-example",
        "example",
        "placeholder",
    ];
    if forbidden.iter().any(|needle| lowered.contains(needle)) {
        return Err(t_with_params(
            "buddy.notification.placeholder_value",
            &[("field", field), ("value", value)],
        ));
    }
    Ok(())
}

fn require_not_forbidden_probe_claim(field: &str, value: &str) -> Result<(), String> {
    let lowered = value.to_ascii_lowercase();
    let forbidden = [
        "echo notification_id=",
        "write-output notification_id=",
        "write-host notification_id=",
        "printf notification_id=",
        "manual proof",
        "manual claim",
        "without real watcher",
        "without real checker",
        "without observing",
        "fake",
        "mock",
        "synthetic",
        "local buddy state test",
        "tui notification queue",
    ];
    if forbidden.iter().any(|needle| lowered.contains(needle)) {
        return Err(t_with_params(
            "buddy.notification.forbidden_probe_text",
            &[("field", field), ("value", value)],
        ));
    }
    Ok(())
}

fn require_sha256(field: &str, value: &str) -> Result<(), String> {
    let valid = value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        return Err(t_with_params(
            "buddy.notification.invalid_sha256",
            &[("field", field)],
        ));
    }
    Ok(())
}

fn require_true(field: &str, value: bool) -> Result<(), String> {
    if !value {
        return Err(t_with_params(
            "buddy.notification.field_must_be_true",
            &[("field", field)],
        ));
    }
    Ok(())
}

fn require_equal(field: &str, actual: &str, expected: &str) -> Result<(), String> {
    if actual != expected {
        return Err(t_with_params(
            "buddy.notification.field_mismatch",
            &[("field", field), ("actual", actual), ("expected", expected)],
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeRole {
    Delivery,
    Callback,
    StateRestore,
}

fn require_role_summary(field: &str, value: &str, role: ProbeRole) -> Result<(), String> {
    if output_has_role_token(value, role) {
        Ok(())
    } else {
        Err(t_with_params(
            "buddy.notification.missing_role_token",
            &[("field", field), ("role", &format!("{role:?}"))],
        ))
    }
}

/// 从环境变量构造真实桌面通知执行器配置。
///
/// 配置缺失时返回机器可审计阻塞报告；调用方必须把该报告暴露给 CI 或人工验收环境。
pub fn desktop_notification_probe_config_from_env(
    env: DesktopNotificationProbeEnv,
) -> Result<DesktopNotificationProbeConfig, Box<DesktopNotificationProbeBlockedReport>> {
    let mut blockers = Vec::new();
    let mut read = |name: &'static str| match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            blockers.push(format!("missing_env:{name}"));
            String::new()
        }
    };

    let config = DesktopNotificationProbeConfig {
        run_id: read(env.run_id),
        platform: current_platform(),
        rust_binary_sha256: read(env.rust_binary_sha256),
        backend_name: read(env.backend_name),
        notification_id: read(env.notification_id),
        deliver_command: read(env.deliver_command),
        callback_command: read(env.callback_command),
        state_restore_command: read(env.state_restore_command),
    };

    if blockers.is_empty() {
        Ok(config)
    } else {
        Err(Box::new(DesktopNotificationProbeBlockedReport {
            scenario: BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            blocked: true,
            platform: config.platform,
            blockers,
            required_env: vec![
                env.run_id,
                env.rust_binary_sha256,
                env.backend_name,
                env.notification_id,
                env.deliver_command,
                env.callback_command,
                env.state_restore_command,
            ],
            marker: BUDDY_DESKTOP_NOTIFICATION_MARKER,
            platform_probe_plan: Some(desktop_notification_probe_plan()),
        }))
    }
}

/// 运行真实桌面通知外部探针并写入证据 JSON。
///
/// 三个命令都必须由外部环境显式提供：投递命令应触发 OS 桌面通知，回调命令应观测
/// click/activate/action/ack/timeout watcher，状态命令应证明恢复后的 Buddy 状态引用同一
/// `notification_id`。每个命令输出都必须包含 `notification_id=<id>`；缺失或不一致会失败。
pub fn run_desktop_notification_probe_from_env(output_path: &Path) -> Result<String, String> {
    let config = desktop_notification_probe_config_from_env(DesktopNotificationProbeEnv::default())
        .map_err(|report| render_desktop_notification_blocked_report_json(&report))?;
    run_desktop_notification_probe(&config, output_path)
}

/// 使用显式配置运行真实桌面通知外部探针并写入证据 JSON。
pub fn run_desktop_notification_probe(
    config: &DesktopNotificationProbeConfig,
    output_path: &Path,
) -> Result<String, String> {
    require_non_empty("run_id", &config.run_id)?;
    require_non_empty("rust_binary_sha256", &config.rust_binary_sha256)?;
    require_non_empty("desktop_notification_backend_name", &config.backend_name)?;
    require_non_empty("notification_id", &config.notification_id)?;
    require_non_empty("deliver_command", &config.deliver_command)?;
    require_non_empty("callback_command", &config.callback_command)?;
    require_non_empty("state_restore_command", &config.state_restore_command)?;
    reject_obvious_fake_probe_command("deliver_command", &config.deliver_command)?;
    reject_obvious_fake_probe_command("callback_command", &config.callback_command)?;
    reject_obvious_fake_probe_command("state_restore_command", &config.state_restore_command)?;

    let delivered = run_probe_command("delivered_event", &config.deliver_command)?;
    let callback = run_probe_command("callback_event", &config.callback_command)?;
    let restored = run_probe_command("state_snapshot", &config.state_restore_command)?;

    require_probe_success(&delivered, &config.notification_id)?;
    require_probe_success(&callback, &config.notification_id)?;
    require_probe_success(&restored, &config.notification_id)?;

    let evidence = serde_json::json!({
        "scenario": BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        "marker": BUDDY_DESKTOP_NOTIFICATION_MARKER,
        "run_id": config.run_id,
        "evidence_runner": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER,
        "evidence_runner_version": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER_VERSION,
        "platform": config.platform,
        "rust_binary_sha256": config.rust_binary_sha256,
        "desktop_notification_backend": true,
        "desktop_notification_backend_name": config.backend_name,
        "notification_delivered": true,
        "notification_id": config.notification_id,
        "callback_or_ack_received": true,
        "state_restored": true,
        "delivery_probe": render_probe_summary(&delivered),
        "callback_source": render_probe_summary(&callback),
        "state_restored_notification_id": config.notification_id,
        "delivered_event": {
            "notification_id": config.notification_id,
            "probe": render_probe_summary(&delivered)
        },
        "callback_event": {
            "notification_id": config.notification_id,
            "probe": render_probe_summary(&callback)
        },
        "state_snapshot": {
            "notification_id": config.notification_id,
            "restored": true,
            "probe": render_probe_summary(&restored)
        },
        "diagnostics": [
            render_probe_diagnostic(&delivered),
            render_probe_diagnostic(&callback),
            render_probe_diagnostic(&restored)
        ]
    });
    let text = serde_json::to_string_pretty(&evidence).map_err(|error| {
        t_with_params(
            "buddy.notification.serialize_failed",
            &[("error", &error.to_string())],
        )
    })?;
    verify_desktop_notification_evidence_json(
        &text,
        BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        BUDDY_DESKTOP_NOTIFICATION_MARKER,
    )?;
    std::fs::write(output_path, text).map_err(|error| {
        t_with_params(
            "buddy.notification.write_failed",
            &[
                ("path", &output_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    Ok(format!(
        "{} evidence_json={} backend={} notification_id={}",
        BUDDY_DESKTOP_NOTIFICATION_MARKER,
        output_path.display(),
        config.backend_name,
        config.notification_id
    ))
}

/// 渲染外部执行器阻塞报告 JSON。
pub fn render_desktop_notification_blocked_report_json(
    report: &DesktopNotificationProbeBlockedReport,
) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|_| "{\"blocked\":true}".to_string())
}

/// 渲染当前平台的 Buddy 桌面通知外部探针计划 JSON。
///
/// 该计划用于配置真实外部验收环境；它不是通过证据，不能被
/// `external-migration-verify-evidence buddy_desktop_notification_loop` 接受。
pub fn render_desktop_notification_probe_plan_json() -> String {
    serde_json::to_string_pretty(&desktop_notification_probe_plan())
        .unwrap_or_else(|_| "{\"blocked\":true}".to_string())
}

/// 渲染 Windows Toast runner kit 的机器契约。
///
/// 该契约不是通过证据；它描述如何在 Windows 验收机上生成三段真实探针命令。
pub fn render_windows_toast_runner_contract_json() -> String {
    serde_json::to_string_pretty(&windows_toast_runner_kit())
        .unwrap_or_else(|_| "{\"blocked\":true}".to_string())
}

/// 返回 Windows Toast runner kit 元数据。
pub fn windows_toast_runner_kit() -> WindowsToastRunnerKit {
    WindowsToastRunnerKit {
        scenario: BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        backend: "Windows Toast",
        version: "1",
        deliver_script: "deliver-toast.ps1",
        callback_script: "verify-callback-proof.ps1",
        state_restore_script: "verify-state-restore-proof.ps1",
        env_template: "windows-toast.env.ps1",
        callback_proof_schema: "callback-proof.schema.json",
        state_restore_proof_schema: "state-restore-proof.schema.json",
        required_env: vec![
            "POEM_BUDDY_NOTIFICATION_RUN_ID",
            "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256",
            "POEM_BUDDY_NOTIFICATION_BACKEND_NAME",
            "POEM_BUDDY_NOTIFICATION_ID",
            "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND",
            "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND",
            "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND",
        ],
        proof_env: vec![
            "POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON",
            "POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON",
        ],
        machine_gates: vec![
            "BurntToast module is installed and imported by deliver-toast.ps1",
            "deliver-toast.ps1 calls New-BurntToastNotification and exits 0 only after invocation succeeds",
            "callback-proof.schema.json describes the required watcher-produced callback proof shape",
            "state-restore-proof.schema.json describes the required Buddy restore proof shape",
            "verify-callback-proof.ps1 reads a watcher-produced proof JSON with matching notification_id, observed=true, source, probe, and non-empty diagnostics",
            "callback proof source must be activate, click, action, ack, timeout, event-log, toast-history, or external-watcher",
            "verify-state-restore-proof.ps1 reads a state restore proof JSON with matching notification_id, restored=true, source, probe, and non-empty diagnostics",
            "buddy-desktop-notification-probe runs the three scripts and emits notification_loop=ok only after strict verifier passes",
        ],
        role_output_tokens: vec![
            "deliver-toast.ps1 stdout must include delivery_probe=BurntToast:New-BurntToastNotification",
            "verify-callback-proof.ps1 stdout must include callback_source=<allowed real source> and callback_probe=<watcher summary>",
            "verify-state-restore-proof.ps1 stdout must include state_restore_source=<real checker> and state_restore_probe=<checker summary>",
        ],
        forbidden_substitutes: vec![
            "echo notification_id=<id> without BurntToast delivery",
            "callback proof JSON created without observing Windows Toast activation/click/action/ack/timeout",
            "state proof JSON created without reloading or inspecting Buddy persisted state",
            "local poem-buddy state tests",
            "TUI notification queue tests",
        ],
    }
}

/// Windows Toast 回调 proof JSON 模式。
pub fn render_windows_toast_callback_proof_schema_json() -> String {
    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "PoemAI Buddy Windows Toast callback proof",
        "type": "object",
        "additionalProperties": false,
        "required": [
            "notification_id",
            "observed",
            "source",
            "probe",
            "diagnostics"
        ],
        "properties": {
            "notification_id": {
                "type": "string",
                "minLength": 1,
                "description": "Must match POEM_BUDDY_NOTIFICATION_ID."
            },
            "observed": {
                "const": true,
                "description": "True only when a real Toast activation/click/action/ack/timeout/event-log/toast-history/external watcher observed this notification."
            },
            "source": {
                "type": "string",
                "enum": [
                    "activate",
                    "click",
                    "action",
                    "ack",
                    "timeout",
                    "event-log",
                    "toast-history",
                    "external-watcher"
                ]
            },
            "probe": {
                "type": "string",
                "minLength": 1,
                "description": "Watcher summary; must not be a manual claim."
            },
            "diagnostics": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "string",
                    "minLength": 1
                }
            }
        }
    })
    .to_string()
}

/// Windows Toast Buddy 状态恢复 proof JSON 模式。
pub fn render_windows_toast_state_restore_proof_schema_json() -> String {
    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "PoemAI Buddy Windows Toast state restore proof",
        "type": "object",
        "additionalProperties": false,
        "required": [
            "notification_id",
            "restored",
            "source",
            "probe",
            "diagnostics"
        ],
        "properties": {
            "notification_id": {
                "type": "string",
                "minLength": 1,
                "description": "Must match POEM_BUDDY_NOTIFICATION_ID."
            },
            "restored": {
                "const": true,
                "description": "True only when a real Buddy restore checker reloads or inspects persisted Buddy state."
            },
            "source": {
                "type": "string",
                "minLength": 1,
                "description": "Expected source is a real Buddy state restore checker, for example buddy-state-restore-check."
            },
            "probe": {
                "type": "string",
                "minLength": 1,
                "description": "Restore checker summary proving the same notification_id."
            },
            "diagnostics": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "string",
                    "minLength": 1
                }
            }
        }
    })
    .to_string()
}

/// Windows Toast 投递脚本。
pub fn render_windows_toast_deliver_script() -> String {
    r#"$ErrorActionPreference = 'Stop'

function Require-Env([string]$Name) {
  $Value = [Environment]::GetEnvironmentVariable($Name)
  if ([string]::IsNullOrWhiteSpace($Value)) {
    throw "missing_env:$Name"
  }
  return $Value
}

$NotificationId = Require-Env 'POEM_BUDDY_NOTIFICATION_ID'
$RunId = Require-Env 'POEM_BUDDY_NOTIFICATION_RUN_ID'

if (-not (Get-Module -ListAvailable -Name BurntToast)) {
  throw 'missing_optional_module:BurntToast'
}

Import-Module BurntToast -ErrorAction Stop

$Title = "PoemAI Buddy"
$Body = "notification_id=$NotificationId run_id=$RunId"
New-BurntToastNotification -Text $Title, $Body -UniqueIdentifier $NotificationId -ErrorAction Stop

Write-Output "notification_id=$NotificationId"
Write-Output "delivery_probe=BurntToast:New-BurntToastNotification"
"#
    .to_string()
}

/// Windows Toast 回调 proof 校验脚本。
pub fn render_windows_toast_callback_script() -> String {
    r#"$ErrorActionPreference = 'Stop'

function Require-Env([string]$Name) {
  $Value = [Environment]::GetEnvironmentVariable($Name)
  if ([string]::IsNullOrWhiteSpace($Value)) {
    throw "missing_env:$Name"
  }
  return $Value
}

$NotificationId = Require-Env 'POEM_BUDDY_NOTIFICATION_ID'
$ProofPath = Require-Env 'POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON'
if (-not (Test-Path -LiteralPath $ProofPath)) {
  throw "missing_callback_proof:$ProofPath"
}

function Reject-ForbiddenProofText([string]$Field, [string]$Value) {
  if ([string]::IsNullOrWhiteSpace($Value)) {
    return
  }
  if ($Value -match '(?i)(echo notification_id=|write-output notification_id=|write-host notification_id=|printf notification_id=|manual proof|manual claim|without real watcher|without observing|fake|mock|synthetic|local buddy state test|tui notification queue|schema-example|template)') {
    throw "forbidden_callback_proof_text:$Field"
  }
}

$Proof = Get-Content -LiteralPath $ProofPath -Raw | ConvertFrom-Json
if ($Proof.notification_id -ne $NotificationId) {
  throw "callback_notification_id_mismatch:$($Proof.notification_id)!=$NotificationId"
}
if ($Proof.observed -ne $true) {
  throw 'callback_not_observed'
}

$AllowedSources = @('activate','click','action','ack','timeout','event-log','toast-history','external-watcher')
if ($AllowedSources -notcontains [string]$Proof.source) {
  throw "unsupported_callback_source:$($Proof.source)"
}
if ([string]::IsNullOrWhiteSpace([string]$Proof.probe)) {
  throw 'missing_callback_probe'
}
Reject-ForbiddenProofText 'probe' ([string]$Proof.probe)
if (-not $Proof.diagnostics -or $Proof.diagnostics.Count -lt 1) {
  throw 'missing_callback_diagnostics'
}
foreach ($Diagnostic in @($Proof.diagnostics)) {
  Reject-ForbiddenProofText 'diagnostics' ([string]$Diagnostic)
}

Write-Output "notification_id=$NotificationId"
Write-Output "callback_source=$($Proof.source)"
Write-Output "callback_probe=$($Proof.probe)"
"# 
    .to_string()
}

/// Windows Toast 状态恢复 proof 校验脚本。
pub fn render_windows_toast_state_restore_script() -> String {
    r#"$ErrorActionPreference = 'Stop'

function Require-Env([string]$Name) {
  $Value = [Environment]::GetEnvironmentVariable($Name)
  if ([string]::IsNullOrWhiteSpace($Value)) {
    throw "missing_env:$Name"
  }
  return $Value
}

$NotificationId = Require-Env 'POEM_BUDDY_NOTIFICATION_ID'
$ProofPath = Require-Env 'POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON'
if (-not (Test-Path -LiteralPath $ProofPath)) {
  throw "missing_state_restore_proof:$ProofPath"
}

function Reject-ForbiddenProofText([string]$Field, [string]$Value) {
  if ([string]::IsNullOrWhiteSpace($Value)) {
    return
  }
  if ($Value -match '(?i)(echo notification_id=|write-output notification_id=|write-host notification_id=|printf notification_id=|manual proof|manual claim|without real checker|without observing|fake|mock|synthetic|local buddy state test|tui notification queue|schema-example|template)') {
    throw "forbidden_state_restore_proof_text:$Field"
  }
}

$Proof = Get-Content -LiteralPath $ProofPath -Raw | ConvertFrom-Json
if ($Proof.notification_id -ne $NotificationId) {
  throw "state_restore_notification_id_mismatch:$($Proof.notification_id)!=$NotificationId"
}
if ($Proof.restored -ne $true) {
  throw 'state_not_restored'
}
if ([string]::IsNullOrWhiteSpace([string]$Proof.source)) {
  throw 'missing_state_restore_source'
}
if ([string]::IsNullOrWhiteSpace([string]$Proof.probe)) {
  throw 'missing_state_restore_probe'
}
Reject-ForbiddenProofText 'probe' ([string]$Proof.probe)
if (-not $Proof.diagnostics -or $Proof.diagnostics.Count -lt 1) {
  throw 'missing_state_restore_diagnostics'
}
foreach ($Diagnostic in @($Proof.diagnostics)) {
  Reject-ForbiddenProofText 'diagnostics' ([string]$Diagnostic)
}

Write-Output "notification_id=$NotificationId"
Write-Output "state_restore_source=$($Proof.source)"
Write-Output "state_restore_probe=$($Proof.probe)"
"#
    .to_string()
}

/// Windows Toast runner kit env 模板。
pub fn render_windows_toast_env_template() -> String {
    r#"$env:POEM_BUDDY_NOTIFICATION_RUN_ID = "run-buddy-notification-<timestamp>"
$env:POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256 = "<sha256 of Rust CLI/native binary>"
$env:POEM_BUDDY_NOTIFICATION_BACKEND_NAME = "Windows Toast"
$env:POEM_BUDDY_NOTIFICATION_ID = "buddy-notification-<unique-id>"

$KitRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$env:POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND = "& '$KitRoot\deliver-toast.ps1'"
$env:POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND = "& '$KitRoot\verify-callback-proof.ps1'"
$env:POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND = "& '$KitRoot\verify-state-restore-proof.ps1'"

# These proof files must be produced by real external watchers/checkers.
# callback proof shape:
#   {"notification_id":"<same id>","observed":true,"source":"activate|click|action|ack|timeout|event-log|toast-history|external-watcher","probe":"real watcher summary","diagnostics":["..."]}
# state proof shape:
#   {"notification_id":"<same id>","restored":true,"source":"buddy-state-restore-check","probe":"real restore checker summary","diagnostics":["..."]}
$env:POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON = "$KitRoot\callback-proof.real.json"
$env:POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON = "$KitRoot\state-restore-proof.real.json"
"# 
    .to_string()
}

/// 生成当前平台的真实桌面通知探针计划。
pub fn desktop_notification_probe_plan() -> DesktopNotificationProbePlan {
    let env = DesktopNotificationProbeEnv::default();
    let required = [
        env.run_id,
        env.rust_binary_sha256,
        env.backend_name,
        env.notification_id,
        env.deliver_command,
        env.callback_command,
        env.state_restore_command,
    ];
    let recommended_env = required
        .iter()
        .map(|name| DesktopNotificationProbeEnvHint {
            name,
            present: std::env::var(name).is_ok_and(|value| !value.trim().is_empty()),
            value_hint: env_value_hint(name),
        })
        .collect::<Vec<_>>();
    let missing = recommended_env
        .iter()
        .filter(|hint| !hint.present)
        .map(|hint| format!("missing_env:{}", hint.name))
        .collect::<Vec<_>>();
    let backend_candidates = desktop_notification_backend_candidates();
    let mut blocked_gates = missing;
    if backend_candidates
        .iter()
        .all(|candidate| !candidate.detected)
    {
        blocked_gates.push("platform_notification_backend_not_detected".to_string());
    }
    blocked_gates.push(
        "real_callback_capture_required: click/activate/action/ack/timeout watcher must observe the OS notification path"
            .to_string(),
    );
    blocked_gates.push(
        "state_restore_probe_required: command must prove restored Buddy state references the same notification_id"
            .to_string(),
    );

    let ready = blocked_gates
        .iter()
        .all(|gate| !gate.starts_with("missing_env:"))
        && backend_candidates
            .iter()
            .any(|candidate| candidate.detected);

    DesktopNotificationProbePlan {
        scenario: BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        platform: current_platform(),
        ready,
        backend_candidates,
        recommended_env,
        blocked_gates,
        forbidden_substitutes: vec![
            "echo notification_id=<id> without observing a real OS notification backend",
            "local poem-buddy state model tests",
            "TUI notification queue tests",
            "manual claim without delivery/callback/state_restore probe output",
        ],
        diagnostics: vec![
            "probe-plan is configuration guidance, not passing evidence".to_string(),
            "Windows Toast runner kit can be generated by xtask buddy-desktop-notification-windows-toast-runner-kit <dir>".to_string(),
            format!(
                "final evidence must be generated by {} and pass external-migration-verify-evidence",
                "buddy-desktop-notification-probe"
            ),
        ],
    }
}

fn env_value_hint(name: &'static str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => {
            if name.ends_with("_COMMAND") {
                "<set: command hidden>".to_string()
            } else {
                value
            }
        }
        _ => env_template_value(name),
    }
}

fn env_template_value(name: &'static str) -> String {
    match name {
        "POEM_BUDDY_NOTIFICATION_RUN_ID" => "run-buddy-notification-<timestamp>".to_string(),
        "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256" => {
            "<sha256 of the Rust CLI/native binary under test>".to_string()
        }
        "POEM_BUDDY_NOTIFICATION_BACKEND_NAME" => {
            desktop_notification_backend_candidates()
                .into_iter()
                .find(|candidate| candidate.detected)
                .map(|candidate| candidate.name)
                .unwrap_or_else(|| "<Windows Toast | macOS UserNotifications | Linux DBus>".to_string())
        }
        "POEM_BUDDY_NOTIFICATION_ID" => "buddy-notification-<unique-id>".to_string(),
        "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND" => {
            "<real command that triggers or observes OS delivery and prints notification_id=<id>>"
                .to_string()
        }
        "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND" => {
            "<real command that observes activation/click/action/ack/timeout and prints notification_id=<id>>"
                .to_string()
        }
        "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND" => {
            "<real command that restores Buddy state and prints notification_id=<id>>".to_string()
        }
        _ => "<set in external E2E environment>".to_string(),
    }
}

fn desktop_notification_backend_candidates() -> Vec<DesktopNotificationBackendCandidate> {
    match std::env::consts::OS {
        "windows" => vec![windows_toast_candidate()],
        "macos" => vec![macos_notification_candidate()],
        "linux" => vec![linux_notification_candidate()],
        other => vec![DesktopNotificationBackendCandidate {
            name: format!("{other} desktop notification backend"),
            detected: false,
            delivery_capability: "unsupported by built-in probe planner".to_string(),
            callback_capability: "unsupported by built-in probe planner".to_string(),
            state_restore_capability: "requires external runner".to_string(),
            deliver_command_template: "<provide platform-specific OS notification delivery probe>"
                .to_string(),
            callback_command_template: "<provide platform-specific callback/ack probe>".to_string(),
            state_restore_command_template: "<provide Buddy state restore probe>".to_string(),
            blockers: vec![format!("unsupported_platform:{other}")],
        }],
    }
}

fn windows_toast_candidate() -> DesktopNotificationBackendCandidate {
    let powershell = powershell_program().is_some();
    let burntoast = powershell
        && powershell_command_succeeds(
            "if (Get-Module -ListAvailable -Name BurntToast) { exit 0 } else { exit 1 }",
        );
    let mut blockers = Vec::new();
    if !powershell {
        blockers.push("missing_command:powershell.exe_or_pwsh.exe".to_string());
    }
    if !burntoast {
        blockers.push("missing_optional_module:BurntToast".to_string());
    }
    blockers.push(
        "callback_capture_required: Windows Toast activation must be observed through real app activator, event log, Toast history, or external watcher"
            .to_string(),
    );

    DesktopNotificationBackendCandidate {
        name: "Windows Toast".to_string(),
        detected: powershell,
        delivery_capability: if burntoast {
            "PowerShell BurntToast module can trigger a real Windows Toast notification".to_string()
        } else {
            "PowerShell is available, but a concrete Toast delivery module/runner must be installed"
                .to_string()
        },
        callback_capability: "requires real activation/click/action/ack watcher; not auto-generated"
            .to_string(),
        state_restore_capability: "requires command that reloads Buddy state and proves notification_id"
            .to_string(),
        deliver_command_template:
            "Generate kit: cargo run -p xtask -- buddy-desktop-notification-windows-toast-runner-kit <dir>; then use <dir>\\deliver-toast.ps1"
                .to_string(),
        callback_command_template:
            "Use <dir>\\verify-callback-proof.ps1 with POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON produced by a real activation/click/action/ack/timeout watcher"
                .to_string(),
        state_restore_command_template:
            "Use <dir>\\verify-state-restore-proof.ps1 with POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON produced by a real Buddy state restore checker"
                .to_string(),
        blockers,
    }
}

fn macos_notification_candidate() -> DesktopNotificationBackendCandidate {
    let osascript = command_available("osascript");
    let terminal_notifier = command_available("terminal-notifier");
    let mut blockers = Vec::new();
    if !osascript && !terminal_notifier {
        blockers.push("missing_command:osascript_or_terminal-notifier".to_string());
    }
    if !terminal_notifier {
        blockers.push(
            "callback_capture_requires:terminal-notifier_or_custom_UserNotifications_runner"
                .to_string(),
        );
    }
    DesktopNotificationBackendCandidate {
        name: "macOS UserNotifications".to_string(),
        detected: osascript || terminal_notifier,
        delivery_capability: "osascript or terminal-notifier can trigger a real user notification".to_string(),
        callback_capability:
            "requires terminal-notifier callback, custom UserNotifications delegate, or external watcher"
                .to_string(),
        state_restore_capability: "requires command that reloads Buddy state and proves notification_id"
            .to_string(),
        deliver_command_template:
            "osascript -e 'display notification \"PoemAI Buddy\" with title \"PoemAI\"'; <verify notification center or watcher>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        callback_command_template:
            "<wait for terminal-notifier callback/custom UserNotifications delegate>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        state_restore_command_template:
            "<run Rust Buddy state restore check against persisted notification state>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        blockers,
    }
}

fn linux_notification_candidate() -> DesktopNotificationBackendCandidate {
    let notify_send = command_available("notify-send");
    let dbus_monitor = command_available("dbus-monitor");
    let mut blockers = Vec::new();
    if !notify_send {
        blockers.push("missing_command:notify-send".to_string());
    }
    if !dbus_monitor {
        blockers
            .push("missing_command:dbus-monitor_for_delivery_or_callback_observation".to_string());
    }
    blockers.push(
        "callback_capture_requires:notification_daemon_action_or_dbus_signal_watcher".to_string(),
    );
    DesktopNotificationBackendCandidate {
        name: "Linux DBus Notifications".to_string(),
        detected: notify_send,
        delivery_capability: "notify-send can trigger org.freedesktop.Notifications delivery".to_string(),
        callback_capability:
            "requires DBus ActionInvoked/NotificationClosed watcher or notification daemon log"
                .to_string(),
        state_restore_capability: "requires command that reloads Buddy state and proves notification_id"
            .to_string(),
        deliver_command_template:
            "notify-send 'PoemAI Buddy' \"$POEM_BUDDY_NOTIFICATION_ID\"; <verify org.freedesktop.Notifications delivery>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        callback_command_template:
            "<wait for DBus ActionInvoked/NotificationClosed for this notification>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        state_restore_command_template:
            "<run Rust Buddy state restore check against persisted notification state>; printf 'notification_id=%s\\n' \"$POEM_BUDDY_NOTIFICATION_ID\""
                .to_string(),
        blockers,
    }
}

fn command_available(command: &str) -> bool {
    if cfg!(windows) {
        Command::new("where.exe")
            .arg(command)
            .output()
            .is_ok_and(|output| output.status.success())
    } else {
        Command::new("sh")
            .arg("-c")
            .arg(format!("command -v '{}'", command.replace('\'', "'\\''")))
            .output()
            .is_ok_and(|output| output.status.success())
    }
}

fn powershell_command_succeeds(script: &str) -> bool {
    let Some(shell) = powershell_program() else {
        return false;
    };
    Command::new(shell)
        .args(["-NoProfile", "-Command", script])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn powershell_program() -> Option<&'static str> {
    ["powershell.exe", "pwsh.exe", "pwsh"]
        .into_iter()
        .find(|program| {
            Command::new(program)
                .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
}

fn reject_obvious_fake_probe_command(field: &str, command: &str) -> Result<(), String> {
    let normalized = command
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .to_ascii_lowercase();
    let compact = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    let only_prints_notification_id = [
        "echo notification_id=",
        "write-output notification_id=",
        "write-host notification_id=",
        "printf notification_id=",
        "cmd /c echo notification_id=",
    ]
    .iter()
    .any(|prefix| compact.starts_with(prefix));
    if only_prints_notification_id {
        return Err(t_with_params(
            "buddy.notification.fake_probe_command",
            &[("field", field)],
        ));
    }

    let has_real_probe_hint = [
        ".ps1",
        "burnttoast",
        "new-burnttoastnotification",
        "osascript",
        "terminal-notifier",
        "notify-send",
        "dbus-monitor",
        "cargo run",
        "poem",
        "watcher",
        "proof",
        "state",
        "toast",
    ]
    .iter()
    .any(|needle| compact.contains(needle));

    if !has_real_probe_hint {
        return Err(t_with_params(
            "buddy.notification.missing_probe_hint",
            &[("field", field)],
        ));
    }
    Ok(())
}

fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn run_probe_command(label: &'static str, command: &str) -> Result<ProbeCommandResult, String> {
    let output = if cfg!(windows) {
        let shell = poem_shell::ShellKind::PowerShell;
        let (program, args) = shell
            .try_program_and_args()
            .ok_or_else(|| shell.unavailable_reason())?;
        Command::new(program).args(args).arg(command).output()
    } else {
        Command::new("sh").arg("-c").arg(command).output()
    }
    .map_err(|error| {
        t_with_params(
            "buddy.notification.probe_launch_failed",
            &[("label", label), ("error", &error.to_string())],
        )
    })?;

    Ok(ProbeCommandResult {
        label,
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        success: output.status.success(),
        code: output.status.code(),
    })
}

fn require_probe_success(result: &ProbeCommandResult, notification_id: &str) -> Result<(), String> {
    if !result.success {
        return Err(t_with_params(
            "buddy.notification.probe_failed",
            &[
                ("label", result.label),
                ("code", &format!("{:?}", result.code)),
                ("stderr", &result.stderr),
            ],
        ));
    }
    let haystack = format!("{}\n{}", result.stdout, result.stderr);
    let expected = format!("notification_id={notification_id}");
    if !haystack.contains(&expected) {
        return Err(t_with_params(
            "buddy.notification.probe_id_mismatch",
            &[("label", result.label), ("expected", &expected)],
        ));
    }
    let role = match result.label {
        "delivered_event" => ProbeRole::Delivery,
        "callback_event" => ProbeRole::Callback,
        "state_snapshot" => ProbeRole::StateRestore,
        _ => {
            return Err(t_with_params(
                "buddy.notification.probe_unknown_label",
                &[("label", result.label)],
            ));
        }
    };
    if !output_has_role_token(&haystack, role) {
        return Err(t_with_params(
            "buddy.notification.probe_missing_role_token",
            &[
                ("label", result.label),
                ("description", role_token_description(role)),
            ],
        ));
    }
    Ok(())
}

fn render_probe_summary(result: &ProbeCommandResult) -> String {
    let role_lines = result
        .stdout
        .lines()
        .chain(result.stderr.lines())
        .filter(|line| output_has_any_role_token(line))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    if !role_lines.is_empty() {
        return format!("{}:{}", result.label, role_lines.join(" "));
    }

    let first_line = result
        .stdout
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(result.label);
    format!("{}:{}", result.label, first_line.trim())
}

fn output_has_any_role_token(text: &str) -> bool {
    output_has_role_token(text, ProbeRole::Delivery)
        || output_has_role_token(text, ProbeRole::Callback)
        || output_has_role_token(text, ProbeRole::StateRestore)
}

fn output_has_role_token(text: &str, role: ProbeRole) -> bool {
    let lowered = text.to_ascii_lowercase();
    match role {
        ProbeRole::Delivery => {
            lowered.contains("delivery_probe=")
                && [
                    "burnttoast",
                    "new-burnttoastnotification",
                    "notify-send",
                    "osascript",
                    "terminal-notifier",
                    "org.freedesktop.notifications",
                    "toast-history",
                ]
                .iter()
                .any(|token| lowered.contains(token))
        }
        ProbeRole::Callback => {
            lowered.contains("callback_source=")
                && [
                    "activate",
                    "click",
                    "action",
                    "ack",
                    "timeout",
                    "event-log",
                    "toast-history",
                    "external-watcher",
                    "dbus",
                ]
                .iter()
                .any(|token| lowered.contains(token))
        }
        ProbeRole::StateRestore => {
            lowered.contains("state_restore_source=")
                && (lowered.contains("buddy-state-restore")
                    || lowered.contains("persisted-state")
                    || lowered.contains("state_restore_probe="))
        }
    }
}

fn role_token_description(role: ProbeRole) -> &'static str {
    match role {
        ProbeRole::Delivery => "delivery_probe=<real OS notification backend>",
        ProbeRole::Callback => {
            "callback_source=activate|click|action|ack|timeout|event-log|toast-history|external-watcher|DBus"
        }
        ProbeRole::StateRestore => {
            "state_restore_source=buddy-state-restore-check|persisted-state plus optional state_restore_probe=<summary>"
        }
    }
}

fn render_probe_diagnostic(result: &ProbeCommandResult) -> String {
    format!(
        "{} success={} code={:?} stdout={} stderr={}",
        result.label, result.success, result.code, result.stdout, result.stderr
    )
}

/// 渲染 Buddy 桌面通知外部 E2E 证据模板。
///
/// 模板带有 `template:true`，必须由真实外部执行器填入结果并移除该字段后才可能通过校验。
pub fn render_desktop_notification_evidence_template_json() -> String {
    serde_json::json!({
        "template": true,
        "scenario": BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        "marker": BUDDY_DESKTOP_NOTIFICATION_MARKER,
        "run_id": "填入真实运行 ID",
        "evidence_runner": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER,
        "evidence_runner_version": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER_VERSION,
        "platform": "填入真实平台",
        "rust_binary_sha256": "填入 Rust CLI 二进制 sha256",
        "desktop_notification_backend": true,
        "desktop_notification_backend_name": "填入真实通知后端",
        "notification_delivered": true,
        "notification_id": "填入真实通知 ID",
        "callback_or_ack_received": true,
        "state_restored": true,
        "delivery_probe": "填入 delivery_probe=BurntToast:New-BurntToastNotification 等真实投递角色 token",
        "callback_source": "填入 callback_source=activate|click|action|ack|timeout|event-log|toast-history|external-watcher 等真实回调角色 token",
        "state_restored_notification_id": "填入与 notification_id 相同的真实通知 ID",
            "delivered_event": {
                "notification_id": "填入与 notification_id 相同的真实通知 ID",
                "probe": "填入 delivery_probe=<真实 OS 通知后端> 摘要"
            },
            "callback_event": {
                "notification_id": "填入与 notification_id 相同的真实通知 ID",
                "probe": "填入 callback_source=<真实回调来源> 摘要"
            },
            "state_snapshot": {
                "notification_id": "填入与 notification_id 相同的真实通知 ID",
                "restored": true,
                "probe": "填入 state_restore_source=<真实状态恢复检查器> 摘要"
            },
        "diagnostics": [
            "填入投递探针、回调探针和状态恢复探针的真实运行摘要"
        ]
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_evidence() -> String {
        serde_json::json!({
            "scenario": BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            "marker": BUDDY_DESKTOP_NOTIFICATION_MARKER,
            "run_id": "run-notification-1",
            "evidence_runner": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER,
            "evidence_runner_version": BUDDY_DESKTOP_NOTIFICATION_EVIDENCE_RUNNER_VERSION,
            "platform": "windows-x86_64",
            "rust_binary_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "desktop_notification_backend": true,
            "desktop_notification_backend_name": "Windows Toast",
            "notification_delivered": true,
            "notification_id": "notification-1",
            "callback_or_ack_received": true,
            "state_restored": true,
            "delivery_probe": "delivery_probe=BurntToast:New-BurntToastNotification",
            "callback_source": "callback_source=activate",
            "state_restored_notification_id": "notification-1",
            "delivered_event": {
                "notification_id": "notification-1",
                "probe": "delivered_event:notification_id=notification-1 delivery_probe=BurntToast:New-BurntToastNotification"
            },
            "callback_event": {
                "notification_id": "notification-1",
                "probe": "callback_event:notification_id=notification-1 callback_source=activate"
            },
            "state_snapshot": {
                "notification_id": "notification-1",
                "restored": true,
                "probe": "state_snapshot:notification_id=notification-1 state_restore_source=buddy-state-restore-check"
            },
            "diagnostics": [
                "delivered_event success=true code=0 stdout=notification_id=notification-1",
                "callback_event success=true code=0 stdout=notification_id=notification-1",
                "state_snapshot success=true code=0 stdout=notification_id=notification-1"
            ]
        })
        .to_string()
    }

    #[test]
    fn desktop_notification_evidence_accepts_verified_loop() {
        let summary = verify_desktop_notification_evidence_json(
            &valid_evidence(),
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap();

        assert_eq!(summary.backend_name, "Windows Toast");
        assert_eq!(summary.notification_id, "notification-1");
        assert!(
            summary
                .render()
                .contains("desktop_notification_evidence=ok")
        );
    }

    #[test]
    fn desktop_notification_evidence_rejects_template() {
        let error = verify_desktop_notification_evidence_json(
            &render_desktop_notification_evidence_template_json(),
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("模板"));
    }

    #[test]
    fn desktop_notification_evidence_requires_callback_source() {
        let text = valid_evidence().replace(r#""callback_source":"callback_source=activate","#, "");
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("callback_source"));
    }

    #[test]
    fn desktop_notification_evidence_requires_role_token_shape() {
        let text = valid_evidence()
            .replace(
                r#""delivery_probe":"delivery_probe=BurntToast:New-BurntToastNotification""#,
                r#""delivery_probe":"toast-history""#,
            )
            .replace(
                r#""callback_source":"callback_source=activate""#,
                r#""callback_source":"activated-callback""#,
            );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        // 错误文本会本地化；字段名才是稳定契约。
        assert!(error.contains("delivery_probe"));
    }

    #[test]
    fn desktop_notification_evidence_links_same_notification_id() {
        let text = valid_evidence().replace(
            r#""callback_event":{"notification_id":"notification-1","probe":"callback_event:notification_id=notification-1 callback_source=activate"}"#,
            r#""callback_event":{"notification_id":"notification-2","probe":"callback_event:notification_id=notification-2 callback_source=activate"}"#,
        );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("callback_event.notification_id"));
    }

    #[test]
    fn desktop_notification_evidence_requires_diagnostics() {
        let text = valid_evidence().replace(
            r#","diagnostics":["delivered_event success=true code=0 stdout=notification_id=notification-1","callback_event success=true code=0 stdout=notification_id=notification-1","state_snapshot success=true code=0 stdout=notification_id=notification-1"]"#,
            "",
        );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("diagnostics"));
    }

    #[test]
    fn desktop_notification_evidence_rejects_schema_example_values() {
        let text =
            valid_evidence().replace("run-notification-1", "schema-example-not-a-real-os-run");
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("占位") || error.contains("示例"));
    }

    #[test]
    fn desktop_notification_evidence_requires_real_sha256_shape() {
        let text = valid_evidence().replace(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "abc123",
        );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("sha256"));
    }

    #[test]
    fn desktop_notification_evidence_rejects_fake_or_manual_probe_claims() {
        let text = valid_evidence().replace(
            "callback_event:notification_id=notification-1 callback_source=activate",
            "callback_event:notification_id=notification-1 callback_source=activate manual proof without observing",
        );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("伪造证明") || error.contains("禁止"));
    }

    #[test]
    fn desktop_notification_probe_rejects_obvious_echo_only_commands() {
        let config = DesktopNotificationProbeConfig {
            run_id: "run-notification-1".to_string(),
            platform: "windows-x86_64".to_string(),
            rust_binary_sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            backend_name: "Windows Toast".to_string(),
            notification_id: "buddy-notification-real-1".to_string(),
            deliver_command: "echo notification_id=buddy-notification-real-1".to_string(),
            callback_command: "echo notification_id=buddy-notification-real-1".to_string(),
            state_restore_command: "echo notification_id=buddy-notification-real-1".to_string(),
        };
        let mut output = std::env::temp_dir();
        output.push("poem-buddy-fake-notification-evidence.json");

        let error = run_desktop_notification_probe(&config, &output).unwrap_err();

        // 使此断言与当前语言环境无关。
        assert!(error.contains("deliver_command"));
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn desktop_notification_probe_requires_role_specific_output_tokens() {
        let config = DesktopNotificationProbeConfig {
            run_id: "run-notification-1".to_string(),
            platform: "windows-x86_64".to_string(),
            rust_binary_sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            backend_name: "Windows Toast".to_string(),
            notification_id: "buddy-notification-real-1".to_string(),
            deliver_command: "powershell.exe -NoProfile -Command \"Write-Output 'notification_id=buddy-notification-real-1'; Write-Output 'delivery_probe=BurntToast:New-BurntToastNotification'\"".to_string(),
            callback_command: "powershell.exe -NoProfile -Command \"Write-Output 'notification_id=buddy-notification-real-1'\" # watcher.ps1".to_string(),
            state_restore_command: "powershell.exe -NoProfile -Command \"Write-Output 'notification_id=buddy-notification-real-1'; Write-Output 'state_restore_source=buddy-state-restore-check'\"".to_string(),
        };
        let mut output = std::env::temp_dir();
        output.push("poem-buddy-missing-callback-token-evidence.json");

        let error = run_desktop_notification_probe(&config, &output).unwrap_err();

        assert!(error.contains("callback_event"));
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn desktop_notification_evidence_requires_event_probe_summaries() {
        let text = valid_evidence().replace(
            r#""delivered_event":{"notification_id":"notification-1","probe":"delivered_event:notification_id=notification-1 delivery_probe=BurntToast:New-BurntToastNotification"}"#,
            r#""delivered_event":{"notification_id":"notification-1","probe":""}"#,
        );
        let error = verify_desktop_notification_evidence_json(
            &text,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();

        assert!(error.contains("delivered_event.probe"));
    }

    #[test]
    fn desktop_notification_probe_env_reports_machine_blockers() {
        let env = DesktopNotificationProbeEnv {
            run_id: "POEM_TEST_BUDDY_MISSING_RUN_ID",
            rust_binary_sha256: "POEM_TEST_BUDDY_MISSING_SHA",
            backend_name: "POEM_TEST_BUDDY_MISSING_BACKEND",
            notification_id: "POEM_TEST_BUDDY_MISSING_ID",
            deliver_command: "POEM_TEST_BUDDY_MISSING_DELIVER",
            callback_command: "POEM_TEST_BUDDY_MISSING_CALLBACK",
            state_restore_command: "POEM_TEST_BUDDY_MISSING_STATE",
        };
        let report = desktop_notification_probe_config_from_env(env).unwrap_err();

        assert!(report.blocked);
        assert!(
            report
                .blockers
                .iter()
                .any(|item| item.contains(env.deliver_command))
        );
        assert!(render_desktop_notification_blocked_report_json(&report).contains("required_env"));
        assert!(
            render_desktop_notification_blocked_report_json(&report)
                .contains("platform_probe_plan")
        );
    }

    #[test]
    fn desktop_notification_probe_plan_is_machine_readable_and_not_evidence() {
        let plan = render_desktop_notification_probe_plan_json();

        assert!(plan.contains(BUDDY_DESKTOP_NOTIFICATION_SCENARIO));
        assert!(plan.contains("backend_candidates"));
        assert!(plan.contains("forbidden_substitutes"));

        let error = verify_desktop_notification_evidence_json(
            &plan,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();
        assert!(error.contains("JSON") || error.contains("marker") || error.contains("run_id"));
    }

    #[test]
    fn windows_toast_runner_kit_documents_real_probe_gates() {
        let contract = render_windows_toast_runner_contract_json();
        let deliver = render_windows_toast_deliver_script();
        let callback = render_windows_toast_callback_script();
        let state = render_windows_toast_state_restore_script();
        let env = render_windows_toast_env_template();
        let callback_schema = render_windows_toast_callback_proof_schema_json();
        let state_schema = render_windows_toast_state_restore_proof_schema_json();

        assert!(contract.contains("Windows Toast"));
        assert!(contract.contains("BurntToast"));
        assert!(contract.contains("forbidden_substitutes"));
        assert!(contract.contains("callback-proof.schema.json"));
        assert!(contract.contains("state-restore-proof.schema.json"));
        assert!(deliver.contains("New-BurntToastNotification"));
        assert!(deliver.contains("missing_optional_module:BurntToast"));
        assert!(callback.contains("POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON"));
        assert!(callback.contains("callback_not_observed"));
        assert!(state.contains("POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON"));
        assert!(state.contains("state_not_restored"));
        assert!(callback.contains("forbidden_callback_proof_text"));
        assert!(state.contains("forbidden_state_restore_proof_text"));
        assert!(env.contains("verify-callback-proof.ps1"));
        assert!(
            callback_schema.contains("\"observed\":true")
                || callback_schema.contains("\"observed\"")
        );
        assert!(callback_schema.contains("external-watcher"));
        assert!(
            state_schema.contains("\"restored\":true") || state_schema.contains("\"restored\"")
        );
        assert!(state_schema.contains("buddy-state-restore-check"));

        let error = verify_desktop_notification_evidence_json(
            &contract,
            BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
            BUDDY_DESKTOP_NOTIFICATION_MARKER,
        )
        .unwrap_err();
        assert!(error.contains("JSON") || error.contains("marker") || error.contains("run_id"));
    }
}
