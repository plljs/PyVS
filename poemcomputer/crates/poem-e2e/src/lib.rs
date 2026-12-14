//! PoemAI 端到端测试体系。
//!
//! 本 crate 覆盖 CLI、TUI、工具、会话、MCP、插件的 E2E 场景定义、
//! 执行、结果收集和报告生成。
//!
//! ## 模块概述
//!
//! - [`harness`] - 进程生命周期管理：启动、输入、输出、超时、终止

pub mod harness;
pub mod parity;

use poem_i18n::{t, t_with_params};
use std::time::Duration;

/// E2E 场景类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum E2eArea {
    /// CLI。
    Cli,
    /// TUI。
    Tui,
    /// 工具。
    Tools,
    /// 会话。
    Session,
    /// MCP。
    Mcp,
    /// 插件。
    Plugins,
    /// 权限。
    Permissions,
    /// 远程。
    Remote,
    /// 任务、Agent 和团队协作。
    TaskAgentTeam,
    /// Bridge 和 Teleport。
    BridgeTeleport,
    /// 语音、Buddy、桌面和 Chrome。
    VoiceBuddyDesktopChrome,
    /// 国际化和语言切换。
    I18nLanguage,
    /// 构建、发布和 xtask。
    BuildRelease,
    /// 沙盒（seccomp/landlock/seatbelt/AppContainer/WFP 网络阻断）。
    Sandbox,
}

impl E2eArea {
    /// 返回区域名称。
    pub fn name(&self) -> &'static str {
        match self {
            E2eArea::Cli => "cli",
            E2eArea::Tui => "tui",
            E2eArea::Tools => "tools",
            E2eArea::Session => "session",
            E2eArea::Mcp => "mcp",
            E2eArea::Plugins => "plugins",
            E2eArea::Permissions => "permissions",
            E2eArea::Remote => "remote",
            E2eArea::TaskAgentTeam => "task_agent_team",
            E2eArea::BridgeTeleport => "bridge_teleport",
            E2eArea::VoiceBuddyDesktopChrome => "voice_buddy_desktop_chrome",
            E2eArea::I18nLanguage => "i18n_language",
            E2eArea::BuildRelease => "build_release",
            E2eArea::Sandbox => "sandbox",
        }
    }

    /// 从稳定文本名称解析 E2E 区域。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "cli" => Some(E2eArea::Cli),
            "tui" => Some(E2eArea::Tui),
            "tools" => Some(E2eArea::Tools),
            "session" => Some(E2eArea::Session),
            "mcp" => Some(E2eArea::Mcp),
            "plugins" => Some(E2eArea::Plugins),
            "permissions" => Some(E2eArea::Permissions),
            "remote" => Some(E2eArea::Remote),
            "task_agent_team" => Some(E2eArea::TaskAgentTeam),
            "bridge_teleport" => Some(E2eArea::BridgeTeleport),
            "voice_buddy_desktop_chrome" => Some(E2eArea::VoiceBuddyDesktopChrome),
            "i18n_language" => Some(E2eArea::I18nLanguage),
            "build_release" => Some(E2eArea::BuildRelease),
            "sandbox" => Some(E2eArea::Sandbox),
            _ => None,
        }
    }
}

/// E2E 场景状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eStatus {
    /// 待执行。
    Pending,
    /// 执行中。
    Running,
    /// 通过。
    Passed,
    /// 失败。
    Failed,
    /// 跳过。
    Skipped,
    /// 超时。
    TimedOut,
}

impl E2eStatus {
    /// 返回状态名称。
    pub fn name(&self) -> &'static str {
        match self {
            E2eStatus::Pending => "pending",
            E2eStatus::Running => "running",
            E2eStatus::Passed => "passed",
            E2eStatus::Failed => "failed",
            E2eStatus::Skipped => "skipped",
            E2eStatus::TimedOut => "timed_out",
        }
    }

    /// 从稳定文本名称解析 E2E 状态。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "pending" => Some(E2eStatus::Pending),
            "running" => Some(E2eStatus::Running),
            "passed" => Some(E2eStatus::Passed),
            "failed" => Some(E2eStatus::Failed),
            "skipped" => Some(E2eStatus::Skipped),
            "timed_out" => Some(E2eStatus::TimedOut),
            _ => None,
        }
    }
}

/// E2E 场景。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct E2eScenario {
    /// 名称。
    pub name: String,
    /// 范围。
    pub area: E2eArea,
    /// 输入。
    pub input: String,
    /// 期望输出片段。
    pub expected: String,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否跳过。
    pub skip: bool,
    /// 依赖的场景名称。
    pub depends_on: Vec<String>,
}

impl E2eScenario {
    /// 创建 E2E 场景。
    ///
    /// `name` 是名称；`area` 是范围；`input` 是输入；`expected` 是期望输出。
    pub fn new(
        name: impl Into<String>,
        area: E2eArea,
        input: impl Into<String>,
        expected: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            area,
            input: input.into(),
            expected: expected.into(),
            timeout: Duration::from_secs(30),
            skip: false,
            depends_on: Vec::new(),
        }
    }

    /// 设置超时时间。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 标记为跳过。
    pub fn with_skip(mut self, skip: bool) -> Self {
        self.skip = skip;
        self
    }

    /// 添加依赖。
    pub fn with_depends_on(mut self, dependency: impl Into<String>) -> Self {
        self.depends_on.push(dependency.into());
        self
    }

    /// 执行内存场景。
    ///
    /// `output` 是实际输出；返回是否匹配。
    pub fn run(&self, output: &str) -> bool {
        output.contains(&self.expected)
    }
}

/// E2E 场景结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct E2eScenarioResult {
    /// 场景名称。
    pub name: String,
    /// 范围。
    pub area: E2eArea,
    /// 状态。
    pub status: E2eStatus,
    /// 实际输出。
    pub actual: String,
    /// 错误信息。
    pub error: Option<String>,
    /// 耗时。
    pub duration: Duration,
}

/// E2E 套件。
#[derive(Debug, Clone)]
pub struct E2eSuite {
    /// 套件名称。
    pub name: String,
    /// 场景列表。
    pub scenarios: Vec<E2eScenario>,
    /// 结果列表。
    pub results: Vec<E2eScenarioResult>,
}

/// 迁移完成度验收审计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationE2eAudit {
    /// 要求覆盖的场景数量。
    pub required: usize,
    /// 已通过的场景数量。
    pub passed: usize,
    /// 缺失执行结果的场景名称。
    pub missing: Vec<String>,
    /// 未通过的场景名称。
    pub failed: Vec<String>,
    /// 被跳过的场景名称。
    pub skipped: Vec<String>,
}

/// E2E 证据导入错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum E2eEvidenceError {
    /// JSON 解析失败。
    InvalidJson {
        /// 行号，从 1 开始。
        line: usize,
        /// 错误原因。
        reason: String,
    },
    /// 必需字段缺失。
    MissingField {
        /// 行号，从 1 开始。
        line: usize,
        /// 字段名称。
        field: String,
    },
    /// 字段值非法。
    InvalidField {
        /// 行号，从 1 开始。
        line: usize,
        /// 字段名称。
        field: String,
        /// 错误原因。
        reason: String,
    },
}

impl std::fmt::Display for E2eEvidenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            E2eEvidenceError::InvalidJson { line, reason } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params(
                        "e2e.evidence.invalidJson",
                        &[("line", &line.to_string()), ("reason", reason.as_str())],
                    )
                )
            }
            E2eEvidenceError::MissingField { line, field } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params(
                        "e2e.evidence.missingField",
                        &[("line", &line.to_string()), ("field", field.as_str())],
                    )
                )
            }
            E2eEvidenceError::InvalidField {
                line,
                field,
                reason,
            } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params(
                        "e2e.evidence.invalidField",
                        &[
                            ("line", &line.to_string()),
                            ("field", field.as_str()),
                            ("reason", reason.as_str()),
                        ],
                    )
                )
            }
        }
    }
}

impl E2eEvidenceError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-e2e evidence 子范围 0xP0016001–0xP0016003。
    pub fn error_code(&self) -> &'static str {
        match self {
            E2eEvidenceError::InvalidJson { .. } => "0xP0016001",
            E2eEvidenceError::MissingField { .. } => "0xP0016002",
            E2eEvidenceError::InvalidField { .. } => "0xP0016003",
        }
    }
}

impl std::error::Error for E2eEvidenceError {}

impl MigrationE2eAudit {
    /// 判断是否满足 100% 迁移验收所需的 E2E 证据。
    pub fn is_complete(&self) -> bool {
        self.required == self.passed
            && self.missing.is_empty()
            && self.failed.is_empty()
            && self.skipped.is_empty()
    }

    /// 渲染阻塞项摘要。
    pub fn blockers(&self) -> Vec<String> {
        let mut blockers = Vec::new();
        for name in &self.missing {
            blockers.push(t_with_params("e2e.audit.missingResult", &[("name", name)]));
        }
        for name in &self.failed {
            blockers.push(t_with_params("e2e.audit.failed", &[("name", name)]));
        }
        for name in &self.skipped {
            blockers.push(t_with_params("e2e.audit.skipped", &[("name", name)]));
        }
        blockers
    }
}

impl E2eSuite {
    /// 创建 E2E 套件。
    ///
    /// `name` 是套件名称。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            scenarios: Vec::new(),
            results: Vec::new(),
        }
    }

    /// 添加场景。
    pub fn add_scenario(&mut self, scenario: E2eScenario) {
        self.scenarios.push(scenario);
    }

    /// 执行所有场景。
    ///
    /// `outputs` 是与场景顺序对应的实际输出。
    pub fn run_all(&mut self, outputs: &[&str]) {
        for (i, scenario) in self.scenarios.iter().enumerate() {
            if scenario.skip {
                self.results.push(E2eScenarioResult {
                    name: scenario.name.clone(),
                    area: scenario.area,
                    status: E2eStatus::Skipped,
                    actual: String::new(),
                    error: None,
                    duration: Duration::ZERO,
                });
                continue;
            }
            let actual = outputs.get(i).copied().unwrap_or("");
            let start = std::time::Instant::now();
            let passed = scenario.run(actual);
            let duration = start.elapsed();
            self.results.push(E2eScenarioResult {
                name: scenario.name.clone(),
                area: scenario.area,
                status: if passed {
                    E2eStatus::Passed
                } else {
                    E2eStatus::Failed
                },
                actual: actual.to_string(),
                error: if passed {
                    None
                } else {
                    Some(t_with_params(
                        "e2e.audit.outputMismatch",
                        &[("expected", &scenario.expected), ("actual", actual)],
                    ))
                },
                duration,
            });
        }
    }

    /// 获取通过数量。
    pub fn passed_count(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.status == E2eStatus::Passed)
            .count()
    }

    /// 获取失败数量。
    pub fn failed_count(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.status == E2eStatus::Failed)
            .count()
    }

    /// 获取跳过数量。
    pub fn skipped_count(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.status == E2eStatus::Skipped)
            .count()
    }

    /// 判断是否全部通过。
    pub fn all_passed(&self) -> bool {
        self.results
            .iter()
            .all(|r| r.status == E2eStatus::Passed || r.status == E2eStatus::Skipped)
    }

    /// 渲染报告。
    pub fn render_report(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "E2E Suite: {} ({} passed, {} failed, {} skipped)",
            self.name,
            self.passed_count(),
            self.failed_count(),
            self.skipped_count(),
        ));
        lines.push(String::new());
        for result in &self.results {
            let status = match result.status {
                E2eStatus::Passed => "ok",
                E2eStatus::Failed => "FAIL",
                E2eStatus::Skipped => "skip",
                E2eStatus::TimedOut => "TIMEOUT",
                _ => "?",
            };
            let mut line = format!(
                "  [{}] {}:{} ({:?})",
                status,
                result.area.name(),
                result.name,
                result.duration,
            );
            if let Some(error) = &result.error {
                line.push_str(&format!(" - {}", error));
            }
            lines.push(line);
        }
        lines.join("\n")
    }
}

/// 审计迁移 100% 所需的 E2E 证据。
///
/// `required` 是必须完成的场景清单；`results` 是真实执行后的结果。
/// 返回值会把缺失、失败和跳过都视为阻塞，避免用未执行场景声明完成迁移。
pub fn audit_required_e2e_evidence(
    required: &[E2eScenario],
    results: &[E2eScenarioResult],
) -> MigrationE2eAudit {
    let mut passed = 0usize;
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    let mut skipped = Vec::new();

    for scenario in required {
        let matching = results
            .iter()
            .filter(|result| result.name == scenario.name && result.area == scenario.area)
            .collect::<Vec<_>>();
        if matching.is_empty() {
            missing.push(required_scenario_label(scenario));
            continue;
        }
        if matching.iter().any(|result| {
            result.status == E2eStatus::Passed
                && scenario.run(&result.actual)
                && required_external_evidence_summary_present(scenario, &result.actual)
        }) {
            passed += 1;
        } else if matching
            .iter()
            .any(|result| result.status == E2eStatus::Passed)
        {
            failed.push(required_e2e_failure_detail(scenario, &matching));
        } else if matching
            .iter()
            .any(|result| result.status == E2eStatus::Failed)
        {
            failed.push(required_e2e_failed_detail(scenario, &matching));
        } else {
            skipped.push(required_scenario_label(scenario));
        }
    }

    MigrationE2eAudit {
        required: required.len(),
        passed,
        missing,
        failed,
        skipped,
    }
}

/// 返回 passed 结果没有计入通过时的明确失败原因。
fn required_e2e_failure_detail(scenario: &E2eScenario, results: &[&E2eScenarioResult]) -> String {
    if !results
        .iter()
        .any(|result| result.status == E2eStatus::Passed && scenario.run(&result.actual))
    {
        return t_with_params(
            "e2e.audit.outputMismatchLabel",
            &[
                ("label", &required_scenario_label(scenario)),
                ("expected", &scenario.expected),
            ],
        );
    }
    if external_evidence_summary_required(scenario)
        && !results.iter().any(|result| {
            result.status == E2eStatus::Passed
                && scenario.run(&result.actual)
                && required_external_evidence_summary_present(scenario, &result.actual)
        })
    {
        return t_with_params(
            "e2e.audit.missingEvidenceSummary",
            &[
                ("label", &required_scenario_label(scenario)),
                (
                    "token",
                    required_external_evidence_summary_token(scenario)
                        .unwrap_or("evidence_json=ok"),
                ),
            ],
        );
    }
    t_with_params(
        "e2e.audit.outputMismatchLabel",
        &[
            ("label", &required_scenario_label(scenario)),
            ("expected", &scenario.expected),
        ],
    )
}

/// 返回 failed 结果的明确阻塞原因，避免完整迁移审计只显示场景名。
fn required_e2e_failed_detail(scenario: &E2eScenario, results: &[&E2eScenarioResult]) -> String {
    let Some(result) = results
        .iter()
        .find(|result| result.status == E2eStatus::Failed)
    else {
        return required_scenario_label(scenario);
    };
    let mut detail = required_scenario_label(scenario);
    if let Some(error) = result
        .error
        .as_deref()
        .filter(|error| !error.trim().is_empty())
    {
        detail.push_str(" failed: ");
        detail.push_str(&single_line_e2e_detail(error));
    }
    if !result.actual.trim().is_empty() {
        detail.push_str(" actual: ");
        detail.push_str(&single_line_e2e_detail(&result.actual));
    }
    detail
}

fn single_line_e2e_detail(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

/// 外部闭环场景必须由 xtask strict verifier 写入结构化 evidence 摘要。
fn required_external_evidence_summary_present(scenario: &E2eScenario, actual: &str) -> bool {
    required_external_evidence_summary_token(scenario)
        .map(|token| actual.contains("evidence_json=ok") && actual.contains(token))
        .unwrap_or(true)
}

fn required_external_evidence_summary_token(scenario: &E2eScenario) -> Option<&'static str> {
    match scenario.name.as_str() {
        "chrome_native_host_browser_loop" => Some("chrome_browser_loop_evidence=ok"),
        "voice_real_stt_tts_roundtrip" => Some("voice_roundtrip_evidence=ok"),
        "buddy_desktop_notification_loop" => Some("desktop_notification_evidence=ok"),
        "release_cross_platform_signed_publish" => Some("release_publish_evidence=ok"),
        _ => None,
    }
}

fn external_evidence_summary_required(scenario: &E2eScenario) -> bool {
    required_external_evidence_summary_token(scenario).is_some()
}

/// 从 JSONL 文本导入 E2E 执行证据。
///
/// `source` 每一行必须是一个 JSON object，字段为 `name`、`area`、`status`、
/// `actual`、`error` 和 `duration_ms`。空行会被忽略，其他非法行会返回明确错误。
pub fn parse_e2e_result_jsonl(source: &str) -> Result<Vec<E2eScenarioResult>, E2eEvidenceError> {
    let mut results = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|error| E2eEvidenceError::InvalidJson {
                line: line_number,
                reason: error.to_string(),
            })?;
        results.push(parse_e2e_result_value(&value, line_number)?);
    }
    Ok(results)
}

/// 把 E2E 执行结果渲染为 JSONL 文本。
///
/// 该函数用于真实 E2E 执行器输出稳定证据；渲染结果可被
/// `parse_e2e_result_jsonl` 重新导入并参与完整迁移审计。
pub fn render_e2e_result_jsonl(results: &[E2eScenarioResult]) -> String {
    results
        .iter()
        .map(|result| {
            let mut object = serde_json::Map::new();
            object.insert(
                "name".to_string(),
                serde_json::Value::String(result.name.clone()),
            );
            object.insert(
                "area".to_string(),
                serde_json::Value::String(result.area.name().to_string()),
            );
            object.insert(
                "status".to_string(),
                serde_json::Value::String(result.status.name().to_string()),
            );
            object.insert(
                "actual".to_string(),
                serde_json::Value::String(result.actual.clone()),
            );
            object.insert(
                "error".to_string(),
                result
                    .error
                    .as_ref()
                    .map(|error| serde_json::Value::String(error.clone()))
                    .unwrap_or(serde_json::Value::Null),
            );
            let duration_ms = result.duration.as_millis().min(u64::MAX as u128) as u64;
            object.insert(
                "duration_ms".to_string(),
                serde_json::Value::Number(duration_ms.into()),
            );
            serde_json::Value::Object(object).to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 解析单条 E2E 证据 JSON object。
fn parse_e2e_result_value(
    value: &serde_json::Value,
    line: usize,
) -> Result<E2eScenarioResult, E2eEvidenceError> {
    if !value.is_object() {
        return Err(E2eEvidenceError::InvalidField {
            line,
            field: "$".to_string(),
            reason: t("e2e.evidence.mustBeJsonObject"),
        });
    }
    let name = required_json_string(value, line, "name")?.to_string();
    let area_name = required_json_string(value, line, "area")?;
    let area = E2eArea::from_name(area_name).ok_or_else(|| E2eEvidenceError::InvalidField {
        line,
        field: "area".to_string(),
        reason: t_with_params("e2e.evidence.unknownArea", &[("area_name", area_name)]),
    })?;
    let status_name = required_json_string(value, line, "status")?;
    let status =
        E2eStatus::from_name(status_name).ok_or_else(|| E2eEvidenceError::InvalidField {
            line,
            field: "status".to_string(),
            reason: t_with_params(
                "e2e.evidence.unknownStatus",
                &[("status_name", status_name)],
            ),
        })?;
    let actual = value
        .get("actual")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let duration_ms = value
        .get("duration_ms")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| E2eEvidenceError::MissingField {
            line,
            field: "duration_ms".to_string(),
        })?;

    Ok(E2eScenarioResult {
        name,
        area,
        status,
        actual,
        error,
        duration: Duration::from_millis(duration_ms),
    })
}

/// 读取必需 JSON 字符串字段。
fn required_json_string<'a>(
    value: &'a serde_json::Value,
    line: usize,
    field: &str,
) -> Result<&'a str, E2eEvidenceError> {
    value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| E2eEvidenceError::MissingField {
            line,
            field: field.to_string(),
        })
}

/// 返回场景标签。
fn required_scenario_label(scenario: &E2eScenario) -> String {
    format!("{}:{}", scenario.area.name(), scenario.name)
}

/// 渲染场景清单。
pub fn render_suite(scenarios: &[E2eScenario]) -> String {
    scenarios
        .iter()
        .map(|scenario| {
            let skip = if scenario.skip { " [skip]" } else { "" };
            format!("{}:{}{}", scenario.area.name(), scenario.name, skip)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 创建 100% 迁移验收所需的 E2E 场景集。
///
/// 这些场景对应 Rust 全量复刻计划中仍不能用单元测试替代的外部闭环。
/// 调用方必须提供真实执行结果；缺失、失败或跳过都不能计入完成。
pub fn required_full_migration_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new(
            "background_task_recovery_cross_process",
            E2eArea::TaskAgentTeam,
            "tasks recover --cross-process",
            "recovered",
        ),
        E2eScenario::new(
            "multi_agent_team_permission_sync",
            E2eArea::TaskAgentTeam,
            "team e2e permission-sync",
            "permission_sync=ok",
        ),
        E2eScenario::new(
            "teleport_remote_takeover_reconnect",
            E2eArea::BridgeTeleport,
            "teleport e2e takeover --drop-transport",
            "takeover=ok",
        ),
        E2eScenario::new(
            "bridge_permission_roundtrip",
            E2eArea::BridgeTeleport,
            "bridge e2e permission-roundtrip",
            "permission_roundtrip=ok",
        ),
        E2eScenario::new(
            "chrome_native_host_browser_loop",
            E2eArea::VoiceBuddyDesktopChrome,
            "chrome e2e native-host",
            "browser_loop=ok",
        ),
        E2eScenario::new(
            "voice_real_stt_tts_roundtrip",
            E2eArea::VoiceBuddyDesktopChrome,
            "voice e2e stt-tts",
            "voice_roundtrip=ok",
        ),
        E2eScenario::new(
            "buddy_desktop_notification_loop",
            E2eArea::VoiceBuddyDesktopChrome,
            "buddy e2e desktop-notification",
            "notification_loop=ok",
        ),
        E2eScenario::new(
            "i18n_language_switch_ui_snapshot",
            E2eArea::I18nLanguage,
            "i18n e2e switch zh-CN",
            "snapshot=ok",
        ),
        E2eScenario::new(
            "release_cross_platform_signed_publish",
            E2eArea::BuildRelease,
            "xtask release e2e --all-targets",
            "publish=ok",
        ),
        E2eScenario::new(
            "release_install_smoke_and_rollback",
            E2eArea::BuildRelease,
            "xtask release e2e --install-smoke --rollback",
            "rollback=ok",
        ),
    ]
}

/// 创建默认 CLI E2E 场景集。
pub fn default_cli_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new("version", E2eArea::Cli, "poem --version", "PoemAI"),
        E2eScenario::new("help", E2eArea::Cli, "poem --help", "USAGE"),
        E2eScenario::new("doctor", E2eArea::Cli, "poem doctor", "PoemAI doctor"),
    ]
}

/// 创建默认工具 E2E 场景集。
pub fn default_tool_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new(
            "file_read",
            E2eArea::Tools,
            "file_read:Cargo.toml",
            "[package]",
        ),
        E2eScenario::new("glob", E2eArea::Tools, "glob:*.rs", ".rs"),
        E2eScenario::new("grep", E2eArea::Tools, "grep:fn main", "fn main"),
    ]
}

/// 创建默认会话 E2E 场景集。
pub fn default_session_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new("create", E2eArea::Session, "session create", "session"),
        E2eScenario::new("resume", E2eArea::Session, "session resume test", "resumed")
            .with_depends_on("create"),
    ]
}

/// 创建默认 MCP E2E 场景集。
pub fn default_mcp_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new("tools_list", E2eArea::Mcp, "mcp tools", "mcp_tool"),
        E2eScenario::new(
            "resources_list",
            E2eArea::Mcp,
            "mcp resources",
            "mcp_resource",
        ),
        E2eScenario::new("prompts_list", E2eArea::Mcp, "mcp prompts", "mcp_prompt"),
    ]
}

/// 创建默认权限 E2E 场景集。
pub fn default_permission_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new(
            "status",
            E2eArea::Permissions,
            "permissions",
            "PoemAI permissions",
        ),
        E2eScenario::new("mode_ask", E2eArea::Permissions, "permissions", "mode=ask"),
    ]
}

/// 创建默认配置 E2E 场景集。
pub fn default_config_scenarios() -> Vec<E2eScenario> {
    vec![
        E2eScenario::new("list", E2eArea::Cli, "config list", "language"),
        E2eScenario::new("get_model", E2eArea::Cli, "config get model", "model"),
        E2eScenario::new(
            "get_enable_all_project_mcp_servers",
            E2eArea::Cli,
            "config get enableAllProjectMcpServers",
            "enableAllProjectMcpServers",
        ),
        E2eScenario::new(
            "get_disabled_mcpjson_servers",
            E2eArea::Cli,
            "config get disabledMcpjsonServers",
            "disabledMcpjsonServers",
        ),
        E2eScenario::new(
            "get_allowed_mcp_servers",
            E2eArea::Cli,
            "config get allowedMcpServers",
            "allowedMcpServers",
        ),
        E2eScenario::new(
            "get_denied_mcp_servers",
            E2eArea::Cli,
            "config get deniedMcpServers",
            "deniedMcpServers",
        ),
        E2eScenario::new(
            "get_allow_managed_mcp_servers_only",
            E2eArea::Cli,
            "config get allowManagedMcpServersOnly",
            "allowManagedMcpServersOnly",
        ),
        E2eScenario::new(
            "get_allow_managed_permission_rules_only",
            E2eArea::Cli,
            "config get allowManagedPermissionRulesOnly",
            "allowManagedPermissionRulesOnly",
        ),
        E2eScenario::new(
            "get_strict_plugin_only_customization",
            E2eArea::Cli,
            "config get strictPluginOnlyCustomization",
            "strictPluginOnlyCustomization",
        ),
        E2eScenario::new(
            "get_status_line",
            E2eArea::Cli,
            "config get statusLine",
            "statusLine",
        ),
        E2eScenario::new("get_hooks", E2eArea::Cli, "config get hooks", "hooks"),
        E2eScenario::new(
            "get_disable_all_hooks",
            E2eArea::Cli,
            "config get disableAllHooks",
            "disableAllHooks",
        ),
        E2eScenario::new(
            "get_default_shell",
            E2eArea::Cli,
            "config get defaultShell",
            "defaultShell",
        ),
        E2eScenario::new(
            "get_allow_managed_hooks_only",
            E2eArea::Cli,
            "config get allowManagedHooksOnly",
            "allowManagedHooksOnly",
        ),
        E2eScenario::new(
            "get_allowed_http_hook_urls",
            E2eArea::Cli,
            "config get allowedHttpHookUrls",
            "allowedHttpHookUrls",
        ),
        E2eScenario::new(
            "get_http_hook_allowed_env_vars",
            E2eArea::Cli,
            "config get httpHookAllowedEnvVars",
            "httpHookAllowedEnvVars",
        ),
        E2eScenario::new(
            "get_respect_gitignore",
            E2eArea::Cli,
            "config get respectGitignore",
            "respectGitignore",
        ),
        E2eScenario::new(
            "get_include_co_authored_by",
            E2eArea::Cli,
            "config get includeCoAuthoredBy",
            "includeCoAuthoredBy",
        ),
        E2eScenario::new(
            "get_include_git_instructions",
            E2eArea::Cli,
            "config get includeGitInstructions",
            "includeGitInstructions",
        ),
        E2eScenario::new(
            "get_available_models",
            E2eArea::Cli,
            "config get availableModels",
            "availableModels",
        ),
        E2eScenario::new(
            "get_model_overrides",
            E2eArea::Cli,
            "config get modelOverrides",
            "modelOverrides",
        ),
        E2eScenario::new(
            "get_settings_schema_url",
            E2eArea::Cli,
            "config get $schema",
            "$schema",
        ),
        E2eScenario::new(
            "get_plugin_configs",
            E2eArea::Cli,
            "config get pluginConfigs",
            "pluginConfigs",
        ),
        E2eScenario::new(
            "get_enabled_plugins",
            E2eArea::Cli,
            "config get enabledPlugins",
            "enabledPlugins",
        ),
        E2eScenario::new("get_env", E2eArea::Cli, "config get env", "env"),
        E2eScenario::new(
            "get_api_key_helper",
            E2eArea::Cli,
            "config get apiKeyHelper",
            "apiKeyHelper",
        ),
        E2eScenario::new(
            "get_aws_credential_export",
            E2eArea::Cli,
            "config get awsCredentialExport",
            "awsCredentialExport",
        ),
        E2eScenario::new(
            "get_aws_auth_refresh",
            E2eArea::Cli,
            "config get awsAuthRefresh",
            "awsAuthRefresh",
        ),
        E2eScenario::new(
            "get_gcp_auth_refresh",
            E2eArea::Cli,
            "config get gcpAuthRefresh",
            "gcpAuthRefresh",
        ),
        E2eScenario::new("get_xaa_idp", E2eArea::Cli, "config get xaaIdp", "xaaIdp"),
        E2eScenario::new("get_sandbox", E2eArea::Cli, "config get sandbox", "sandbox"),
        E2eScenario::new(
            "get_force_login_method",
            E2eArea::Cli,
            "config get forceLoginMethod",
            "forceLoginMethod",
        ),
        E2eScenario::new(
            "get_effort_level",
            E2eArea::Cli,
            "config get effortLevel",
            "effortLevel",
        ),
        E2eScenario::new(
            "get_file_suggestion",
            E2eArea::Cli,
            "config get fileSuggestion",
            "fileSuggestion",
        ),
        E2eScenario::new(
            "get_attribution",
            E2eArea::Cli,
            "config get attribution",
            "attribution",
        ),
        E2eScenario::new(
            "get_ssh_configs",
            E2eArea::Cli,
            "config get sshConfigs",
            "sshConfigs",
        ),
        E2eScenario::new(
            "get_extra_known_marketplaces",
            E2eArea::Cli,
            "config get extraKnownMarketplaces",
            "extraKnownMarketplaces",
        ),
        E2eScenario::new(
            "get_strict_known_marketplaces",
            E2eArea::Cli,
            "config get strictKnownMarketplaces",
            "strictKnownMarketplaces",
        ),
        E2eScenario::new(
            "get_blocked_marketplaces",
            E2eArea::Cli,
            "config get blockedMarketplaces",
            "blockedMarketplaces",
        ),
        E2eScenario::new(
            "get_remote_default_environment_id",
            E2eArea::Cli,
            "config get remote.defaultEnvironmentId",
            "remote.defaultEnvironmentId",
        ),
        E2eScenario::new(
            "get_worktree_symlink_directories",
            E2eArea::Cli,
            "config get worktree.symlinkDirectories",
            "worktree.symlinkDirectories",
        ),
        E2eScenario::new(
            "get_worktree_sparse_paths",
            E2eArea::Cli,
            "config get worktree.sparsePaths",
            "worktree.sparsePaths",
        ),
        E2eScenario::new(
            "get_spinner_tips_enabled",
            E2eArea::Cli,
            "config get spinnerTipsEnabled",
            "spinnerTipsEnabled",
        ),
        E2eScenario::new(
            "get_spinner_verbs",
            E2eArea::Cli,
            "config get spinnerVerbs",
            "spinnerVerbs",
        ),
        E2eScenario::new(
            "get_spinner_tips_override",
            E2eArea::Cli,
            "config get spinnerTipsOverride",
            "spinnerTipsOverride",
        ),
        E2eScenario::new(
            "get_syntax_highlighting_disabled",
            E2eArea::Cli,
            "config get syntaxHighlightingDisabled",
            "syntaxHighlightingDisabled",
        ),
        E2eScenario::new(
            "get_terminal_title_from_rename",
            E2eArea::Cli,
            "config get terminalTitleFromRename",
            "terminalTitleFromRename",
        ),
        E2eScenario::new(
            "get_force_login_org_uuid",
            E2eArea::Cli,
            "config get forceLoginOrgUUID",
            "forceLoginOrgUUID",
        ),
        E2eScenario::new(
            "get_otel_headers_helper",
            E2eArea::Cli,
            "config get otelHeadersHelper",
            "otelHeadersHelper",
        ),
        E2eScenario::new(
            "get_feedback_survey_rate",
            E2eArea::Cli,
            "config get feedbackSurveyRate",
            "feedbackSurveyRate",
        ),
        E2eScenario::new(
            "get_company_announcements",
            E2eArea::Cli,
            "config get companyAnnouncements",
            "companyAnnouncements",
        ),
        E2eScenario::new(
            "get_auto_updates_channel",
            E2eArea::Cli,
            "config get autoUpdatesChannel",
            "autoUpdatesChannel",
        ),
        E2eScenario::new(
            "get_disable_deep_link_registration",
            E2eArea::Cli,
            "config get disableDeepLinkRegistration",
            "disableDeepLinkRegistration",
        ),
        E2eScenario::new(
            "get_poemai_md_excludes",
            E2eArea::Cli,
            "config get poemaiMdExcludes",
            "poemaiMdExcludes",
        ),
        E2eScenario::new(
            "get_output_style",
            E2eArea::Cli,
            "config get outputStyle",
            "outputStyle",
        ),
        E2eScenario::new(
            "get_advisor_model",
            E2eArea::Cli,
            "config get advisorModel",
            "advisorModel",
        ),
        E2eScenario::new(
            "get_fast_mode",
            E2eArea::Cli,
            "config get fastMode",
            "fastMode",
        ),
        E2eScenario::new(
            "get_fast_mode_per_session_opt_in",
            E2eArea::Cli,
            "config get fastModePerSessionOptIn",
            "fastModePerSessionOptIn",
        ),
        E2eScenario::new("get_agent", E2eArea::Cli, "config get agent", "agent"),
        E2eScenario::new(
            "get_minimum_version",
            E2eArea::Cli,
            "config get minimumVersion",
            "minimumVersion",
        ),
        E2eScenario::new(
            "get_plugin_trust_message",
            E2eArea::Cli,
            "config get pluginTrustMessage",
            "pluginTrustMessage",
        ),
        E2eScenario::new(
            "get_always_thinking_enabled",
            E2eArea::Cli,
            "config get alwaysThinkingEnabled",
            "alwaysThinkingEnabled",
        ),
        E2eScenario::new("get_verbose", E2eArea::Cli, "config get verbose", "verbose"),
        E2eScenario::new(
            "get_preferred_notif_channel",
            E2eArea::Cli,
            "config get preferredNotifChannel",
            "preferredNotifChannel",
        ),
        E2eScenario::new(
            "get_editor_mode",
            E2eArea::Cli,
            "config get editorMode",
            "editorMode",
        ),
        E2eScenario::new(
            "get_teammate_mode",
            E2eArea::Cli,
            "config get teammateMode",
            "teammateMode",
        ),
        E2eScenario::new(
            "get_permissions_default_mode",
            E2eArea::Cli,
            "config get permissions.defaultMode",
            "permissions.defaultMode",
        ),
        E2eScenario::new("get_theme", E2eArea::Cli, "config get theme", "theme"),
        E2eScenario::new(
            "get_voice_enabled",
            E2eArea::Cli,
            "config get voiceEnabled",
            "voiceEnabled",
        ),
        E2eScenario::new(
            "get_remote_control_at_startup",
            E2eArea::Cli,
            "config get remoteControlAtStartup",
            "remoteControlAtStartup",
        ),
        E2eScenario::new(
            "get_classifier_permissions_enabled",
            E2eArea::Cli,
            "config get classifierPermissionsEnabled",
            "classifierPermissionsEnabled",
        ),
        E2eScenario::new(
            "get_min_sleep_duration_ms",
            E2eArea::Cli,
            "config get minSleepDurationMs",
            "minSleepDurationMs",
        ),
        E2eScenario::new(
            "get_max_sleep_duration_ms",
            E2eArea::Cli,
            "config get maxSleepDurationMs",
            "maxSleepDurationMs",
        ),
        E2eScenario::new(
            "get_prompt_suggestion_enabled",
            E2eArea::Cli,
            "config get promptSuggestionEnabled",
            "promptSuggestionEnabled",
        ),
        E2eScenario::new(
            "get_show_clear_context_on_plan_accept",
            E2eArea::Cli,
            "config get showClearContextOnPlanAccept",
            "showClearContextOnPlanAccept",
        ),
        E2eScenario::new(
            "get_channels_enabled",
            E2eArea::Cli,
            "config get channelsEnabled",
            "channelsEnabled",
        ),
        E2eScenario::new(
            "get_prefers_reduced_motion",
            E2eArea::Cli,
            "config get prefersReducedMotion",
            "prefersReducedMotion",
        ),
        E2eScenario::new(
            "get_show_thinking_summaries",
            E2eArea::Cli,
            "config get showThinkingSummaries",
            "showThinkingSummaries",
        ),
        E2eScenario::new(
            "get_assistant",
            E2eArea::Cli,
            "config get assistant",
            "assistant",
        ),
        E2eScenario::new(
            "get_assistant_name",
            E2eArea::Cli,
            "config get assistantName",
            "assistantName",
        ),
        E2eScenario::new(
            "get_allowed_channel_plugins",
            E2eArea::Cli,
            "config get allowedChannelPlugins",
            "allowedChannelPlugins",
        ),
        E2eScenario::new(
            "get_default_view",
            E2eArea::Cli,
            "config get defaultView",
            "defaultView",
        ),
        E2eScenario::new(
            "get_task_complete_notif_enabled",
            E2eArea::Cli,
            "config get taskCompleteNotifEnabled",
            "taskCompleteNotifEnabled",
        ),
        E2eScenario::new(
            "get_input_needed_notif_enabled",
            E2eArea::Cli,
            "config get inputNeededNotifEnabled",
            "inputNeededNotifEnabled",
        ),
        E2eScenario::new(
            "get_agent_push_notif_enabled",
            E2eArea::Cli,
            "config get agentPushNotifEnabled",
            "agentPushNotifEnabled",
        ),
        E2eScenario::new(
            "get_auto_compact_enabled",
            E2eArea::Cli,
            "config get autoCompactEnabled",
            "autoCompactEnabled",
        ),
        E2eScenario::new(
            "get_file_checkpointing_enabled",
            E2eArea::Cli,
            "config get fileCheckpointingEnabled",
            "fileCheckpointingEnabled",
        ),
        E2eScenario::new(
            "get_terminal_progress_bar_enabled",
            E2eArea::Cli,
            "config get terminalProgressBarEnabled",
            "terminalProgressBarEnabled",
        ),
        E2eScenario::new(
            "get_todo_feature_enabled",
            E2eArea::Cli,
            "config get todoFeatureEnabled",
            "todoFeatureEnabled",
        ),
        E2eScenario::new(
            "get_show_turn_duration",
            E2eArea::Cli,
            "config get showTurnDuration",
            "showTurnDuration",
        ),
        E2eScenario::new(
            "get_auto_memory_enabled",
            E2eArea::Cli,
            "config get autoMemoryEnabled",
            "autoMemoryEnabled",
        ),
        E2eScenario::new(
            "get_auto_memory_directory",
            E2eArea::Cli,
            "config get autoMemoryDirectory",
            "autoMemoryDirectory",
        ),
        E2eScenario::new(
            "get_auto_dream_enabled",
            E2eArea::Cli,
            "config get autoDreamEnabled",
            "autoDreamEnabled",
        ),
        E2eScenario::new(
            "get_cleanup_period_days",
            E2eArea::Cli,
            "config get cleanupPeriodDays",
            "cleanupPeriodDays",
        ),
        E2eScenario::new(
            "get_disable_auto_mode",
            E2eArea::Cli,
            "config get disableAutoMode",
            "disableAutoMode",
        ),
        E2eScenario::new(
            "get_skip_dangerous_mode_permission_prompt",
            E2eArea::Cli,
            "config get skipDangerousModePermissionPrompt",
            "skipDangerousModePermissionPrompt",
        ),
        E2eScenario::new(
            "get_skip_auto_permission_prompt",
            E2eArea::Cli,
            "config get skipAutoPermissionPrompt",
            "skipAutoPermissionPrompt",
        ),
        E2eScenario::new(
            "get_use_auto_mode_during_plan",
            E2eArea::Cli,
            "config get useAutoModeDuringPlan",
            "useAutoModeDuringPlan",
        ),
        E2eScenario::new(
            "get_auto_mode",
            E2eArea::Cli,
            "config get autoMode",
            "autoMode",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 E2E 场景执行。
    #[test]
    fn e2e_scenario_matches_expected_output() {
        let scenario = E2eScenario::new("doctor", E2eArea::Cli, "poem doctor", "OK");
        assert!(scenario.run("doctor OK"));
        assert!(!scenario.run("doctor FAIL"));
    }

    /// 校验场景跳过。
    #[test]
    fn e2e_scenario_skip() {
        let scenario = E2eScenario::new("test", E2eArea::Cli, "input", "output").with_skip(true);
        assert!(scenario.skip);
    }

    /// 校验场景超时配置。
    #[test]
    fn e2e_scenario_timeout() {
        let scenario = E2eScenario::new("test", E2eArea::Cli, "input", "output")
            .with_timeout(Duration::from_secs(60));
        assert_eq!(scenario.timeout, Duration::from_secs(60));
    }

    /// 校验 E2E 套件执行。
    #[test]
    fn e2e_suite_run_all() {
        let mut suite = E2eSuite::new("test");
        suite.add_scenario(E2eScenario::new("a", E2eArea::Cli, "input", "expected"));
        suite.add_scenario(E2eScenario::new("b", E2eArea::Tools, "input", "expected"));
        suite.run_all(&["expected", "other"]);
        assert_eq!(suite.passed_count(), 1);
        assert_eq!(suite.failed_count(), 1);
        assert!(!suite.all_passed());
    }

    /// 校验 E2E 套件跳过。
    #[test]
    fn e2e_suite_skip() {
        let mut suite = E2eSuite::new("test");
        suite
            .add_scenario(E2eScenario::new("a", E2eArea::Cli, "input", "expected").with_skip(true));
        suite.run_all(&[]);
        assert_eq!(suite.skipped_count(), 1);
        assert!(suite.all_passed());
    }

    /// 校验场景清单渲染。
    #[test]
    fn render_suite_format() {
        let scenarios = default_cli_scenarios();
        let rendered = render_suite(&scenarios);
        assert!(rendered.contains("cli:version"));
        assert!(rendered.contains("cli:doctor"));
    }

    /// 校验默认场景集。
    #[test]
    fn default_scenarios_not_empty() {
        assert!(!default_cli_scenarios().is_empty());
        assert!(!default_tool_scenarios().is_empty());
        assert!(!default_session_scenarios().is_empty());
        assert!(!default_mcp_scenarios().is_empty());
        assert!(!default_permission_scenarios().is_empty());
        assert!(!default_config_scenarios().is_empty());
    }

    #[test]
    fn default_config_scenarios_cover_cleanup_period_days() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_cleanup_period_days"
                && scenario.input == "config get cleanupPeriodDays"
                && scenario.expected == "cleanupPeriodDays"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_always_thinking_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_always_thinking_enabled"
                && scenario.input == "config get alwaysThinkingEnabled"
                && scenario.expected == "alwaysThinkingEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_mcp_project_approval_settings() {
        let scenarios = default_config_scenarios();
        for (name, input, expected) in [
            (
                "get_enable_all_project_mcp_servers",
                "config get enableAllProjectMcpServers",
                "enableAllProjectMcpServers",
            ),
            (
                "get_disabled_mcpjson_servers",
                "config get disabledMcpjsonServers",
                "disabledMcpjsonServers",
            ),
            (
                "get_allowed_mcp_servers",
                "config get allowedMcpServers",
                "allowedMcpServers",
            ),
            (
                "get_denied_mcp_servers",
                "config get deniedMcpServers",
                "deniedMcpServers",
            ),
            (
                "get_allow_managed_mcp_servers_only",
                "config get allowManagedMcpServersOnly",
                "allowManagedMcpServersOnly",
            ),
            (
                "get_allow_managed_permission_rules_only",
                "config get allowManagedPermissionRulesOnly",
                "allowManagedPermissionRulesOnly",
            ),
            (
                "get_strict_plugin_only_customization",
                "config get strictPluginOnlyCustomization",
                "strictPluginOnlyCustomization",
            ),
            ("get_status_line", "config get statusLine", "statusLine"),
            (
                "get_disable_all_hooks",
                "config get disableAllHooks",
                "disableAllHooks",
            ),
            (
                "get_default_shell",
                "config get defaultShell",
                "defaultShell",
            ),
            (
                "get_allow_managed_hooks_only",
                "config get allowManagedHooksOnly",
                "allowManagedHooksOnly",
            ),
            (
                "get_allowed_http_hook_urls",
                "config get allowedHttpHookUrls",
                "allowedHttpHookUrls",
            ),
            (
                "get_http_hook_allowed_env_vars",
                "config get httpHookAllowedEnvVars",
                "httpHookAllowedEnvVars",
            ),
            (
                "get_respect_gitignore",
                "config get respectGitignore",
                "respectGitignore",
            ),
            (
                "get_include_co_authored_by",
                "config get includeCoAuthoredBy",
                "includeCoAuthoredBy",
            ),
            (
                "get_include_git_instructions",
                "config get includeGitInstructions",
                "includeGitInstructions",
            ),
            (
                "get_available_models",
                "config get availableModels",
                "availableModels",
            ),
            (
                "get_model_overrides",
                "config get modelOverrides",
                "modelOverrides",
            ),
            ("get_settings_schema_url", "config get $schema", "$schema"),
            (
                "get_plugin_configs",
                "config get pluginConfigs",
                "pluginConfigs",
            ),
            (
                "get_enabled_plugins",
                "config get enabledPlugins",
                "enabledPlugins",
            ),
            ("get_env", "config get env", "env"),
            (
                "get_api_key_helper",
                "config get apiKeyHelper",
                "apiKeyHelper",
            ),
            (
                "get_aws_credential_export",
                "config get awsCredentialExport",
                "awsCredentialExport",
            ),
            (
                "get_aws_auth_refresh",
                "config get awsAuthRefresh",
                "awsAuthRefresh",
            ),
            (
                "get_gcp_auth_refresh",
                "config get gcpAuthRefresh",
                "gcpAuthRefresh",
            ),
            ("get_xaa_idp", "config get xaaIdp", "xaaIdp"),
            ("get_sandbox", "config get sandbox", "sandbox"),
            (
                "get_disable_auto_mode",
                "config get disableAutoMode",
                "disableAutoMode",
            ),
            (
                "get_skip_dangerous_mode_permission_prompt",
                "config get skipDangerousModePermissionPrompt",
                "skipDangerousModePermissionPrompt",
            ),
            (
                "get_skip_auto_permission_prompt",
                "config get skipAutoPermissionPrompt",
                "skipAutoPermissionPrompt",
            ),
            (
                "get_use_auto_mode_during_plan",
                "config get useAutoModeDuringPlan",
                "useAutoModeDuringPlan",
            ),
            ("get_auto_mode", "config get autoMode", "autoMode"),
            (
                "get_force_login_method",
                "config get forceLoginMethod",
                "forceLoginMethod",
            ),
            ("get_effort_level", "config get effortLevel", "effortLevel"),
            (
                "get_file_suggestion",
                "config get fileSuggestion",
                "fileSuggestion",
            ),
            ("get_attribution", "config get attribution", "attribution"),
            ("get_ssh_configs", "config get sshConfigs", "sshConfigs"),
            (
                "get_extra_known_marketplaces",
                "config get extraKnownMarketplaces",
                "extraKnownMarketplaces",
            ),
            (
                "get_strict_known_marketplaces",
                "config get strictKnownMarketplaces",
                "strictKnownMarketplaces",
            ),
            (
                "get_blocked_marketplaces",
                "config get blockedMarketplaces",
                "blockedMarketplaces",
            ),
            (
                "get_remote_default_environment_id",
                "config get remote.defaultEnvironmentId",
                "remote.defaultEnvironmentId",
            ),
            (
                "get_worktree_symlink_directories",
                "config get worktree.symlinkDirectories",
                "worktree.symlinkDirectories",
            ),
            (
                "get_worktree_sparse_paths",
                "config get worktree.sparsePaths",
                "worktree.sparsePaths",
            ),
            (
                "get_spinner_tips_enabled",
                "config get spinnerTipsEnabled",
                "spinnerTipsEnabled",
            ),
            (
                "get_spinner_verbs",
                "config get spinnerVerbs",
                "spinnerVerbs",
            ),
            (
                "get_spinner_tips_override",
                "config get spinnerTipsOverride",
                "spinnerTipsOverride",
            ),
            (
                "get_syntax_highlighting_disabled",
                "config get syntaxHighlightingDisabled",
                "syntaxHighlightingDisabled",
            ),
            (
                "get_terminal_title_from_rename",
                "config get terminalTitleFromRename",
                "terminalTitleFromRename",
            ),
            (
                "get_force_login_org_uuid",
                "config get forceLoginOrgUUID",
                "forceLoginOrgUUID",
            ),
            (
                "get_otel_headers_helper",
                "config get otelHeadersHelper",
                "otelHeadersHelper",
            ),
            (
                "get_feedback_survey_rate",
                "config get feedbackSurveyRate",
                "feedbackSurveyRate",
            ),
            (
                "get_company_announcements",
                "config get companyAnnouncements",
                "companyAnnouncements",
            ),
            (
                "get_auto_updates_channel",
                "config get autoUpdatesChannel",
                "autoUpdatesChannel",
            ),
            (
                "get_disable_deep_link_registration",
                "config get disableDeepLinkRegistration",
                "disableDeepLinkRegistration",
            ),
            (
                "get_poemai_md_excludes",
                "config get poemaiMdExcludes",
                "poemaiMdExcludes",
            ),
            ("get_output_style", "config get outputStyle", "outputStyle"),
            (
                "get_advisor_model",
                "config get advisorModel",
                "advisorModel",
            ),
            ("get_fast_mode", "config get fastMode", "fastMode"),
            (
                "get_fast_mode_per_session_opt_in",
                "config get fastModePerSessionOptIn",
                "fastModePerSessionOptIn",
            ),
            ("get_agent", "config get agent", "agent"),
            (
                "get_minimum_version",
                "config get minimumVersion",
                "minimumVersion",
            ),
            (
                "get_plugin_trust_message",
                "config get pluginTrustMessage",
                "pluginTrustMessage",
            ),
        ] {
            assert!(scenarios.iter().any(|scenario| {
                scenario.name == name && scenario.input == input && scenario.expected == expected
            }));
        }
    }

    #[test]
    fn default_config_scenarios_cover_hooks_settings() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_hooks"
                && scenario.input == "config get hooks"
                && scenario.expected == "hooks"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_verbose() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_verbose"
                && scenario.input == "config get verbose"
                && scenario.expected == "verbose"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_preferred_notif_channel() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_preferred_notif_channel"
                && scenario.input == "config get preferredNotifChannel"
                && scenario.expected == "preferredNotifChannel"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_editor_mode() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_editor_mode"
                && scenario.input == "config get editorMode"
                && scenario.expected == "editorMode"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_teammate_mode() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_teammate_mode"
                && scenario.input == "config get teammateMode"
                && scenario.expected == "teammateMode"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_permissions_default_mode() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_permissions_default_mode"
                && scenario.input == "config get permissions.defaultMode"
                && scenario.expected == "permissions.defaultMode"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_theme() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_theme"
                && scenario.input == "config get theme"
                && scenario.expected == "theme"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_voice_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_voice_enabled"
                && scenario.input == "config get voiceEnabled"
                && scenario.expected == "voiceEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_remote_control_at_startup() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_remote_control_at_startup"
                && scenario.input == "config get remoteControlAtStartup"
                && scenario.expected == "remoteControlAtStartup"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_classifier_permissions_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_classifier_permissions_enabled"
                && scenario.input == "config get classifierPermissionsEnabled"
                && scenario.expected == "classifierPermissionsEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_sleep_duration_settings() {
        let scenarios = default_config_scenarios();
        for (name, input, expected) in [
            (
                "get_min_sleep_duration_ms",
                "config get minSleepDurationMs",
                "minSleepDurationMs",
            ),
            (
                "get_max_sleep_duration_ms",
                "config get maxSleepDurationMs",
                "maxSleepDurationMs",
            ),
        ] {
            assert!(scenarios.iter().any(|scenario| {
                scenario.name == name && scenario.input == input && scenario.expected == expected
            }));
        }
    }

    #[test]
    fn default_config_scenarios_cover_push_notification_settings() {
        let scenarios = default_config_scenarios();
        for (name, input, expected) in [
            (
                "get_task_complete_notif_enabled",
                "config get taskCompleteNotifEnabled",
                "taskCompleteNotifEnabled",
            ),
            (
                "get_input_needed_notif_enabled",
                "config get inputNeededNotifEnabled",
                "inputNeededNotifEnabled",
            ),
            (
                "get_agent_push_notif_enabled",
                "config get agentPushNotifEnabled",
                "agentPushNotifEnabled",
            ),
        ] {
            assert!(scenarios.iter().any(|scenario| {
                scenario.name == name && scenario.input == input && scenario.expected == expected
            }));
        }
    }

    #[test]
    fn default_config_scenarios_cover_auto_compact_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_auto_compact_enabled"
                && scenario.input == "config get autoCompactEnabled"
                && scenario.expected == "autoCompactEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_misc_settings_booleans() {
        let scenarios = default_config_scenarios();
        for (name, input, expected) in [
            (
                "get_prompt_suggestion_enabled",
                "config get promptSuggestionEnabled",
                "promptSuggestionEnabled",
            ),
            (
                "get_show_clear_context_on_plan_accept",
                "config get showClearContextOnPlanAccept",
                "showClearContextOnPlanAccept",
            ),
            (
                "get_channels_enabled",
                "config get channelsEnabled",
                "channelsEnabled",
            ),
            (
                "get_prefers_reduced_motion",
                "config get prefersReducedMotion",
                "prefersReducedMotion",
            ),
            (
                "get_show_thinking_summaries",
                "config get showThinkingSummaries",
                "showThinkingSummaries",
            ),
        ] {
            assert!(scenarios.iter().any(|scenario| {
                scenario.name == name && scenario.input == input && scenario.expected == expected
            }));
        }
    }

    #[test]
    fn default_config_scenarios_cover_kairos_and_channel_settings() {
        let scenarios = default_config_scenarios();
        for (name, input, expected) in [
            ("get_assistant", "config get assistant", "assistant"),
            (
                "get_assistant_name",
                "config get assistantName",
                "assistantName",
            ),
            (
                "get_allowed_channel_plugins",
                "config get allowedChannelPlugins",
                "allowedChannelPlugins",
            ),
            ("get_default_view", "config get defaultView", "defaultView"),
        ] {
            assert!(scenarios.iter().any(|scenario| {
                scenario.name == name && scenario.input == input && scenario.expected == expected
            }));
        }
    }

    #[test]
    fn default_config_scenarios_cover_file_checkpointing_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_file_checkpointing_enabled"
                && scenario.input == "config get fileCheckpointingEnabled"
                && scenario.expected == "fileCheckpointingEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_terminal_progress_bar_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_terminal_progress_bar_enabled"
                && scenario.input == "config get terminalProgressBarEnabled"
                && scenario.expected == "terminalProgressBarEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_todo_feature_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_todo_feature_enabled"
                && scenario.input == "config get todoFeatureEnabled"
                && scenario.expected == "todoFeatureEnabled"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_show_turn_duration() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_show_turn_duration"
                && scenario.input == "config get showTurnDuration"
                && scenario.expected == "showTurnDuration"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_auto_memory_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_auto_memory_enabled"
                && scenario.input == "config get autoMemoryEnabled"
                && scenario.expected == "autoMemoryEnabled"
        }));
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_auto_memory_directory"
                && scenario.input == "config get autoMemoryDirectory"
                && scenario.expected == "autoMemoryDirectory"
        }));
    }

    #[test]
    fn default_config_scenarios_cover_auto_dream_enabled() {
        let scenarios = default_config_scenarios();
        assert!(scenarios.iter().any(|scenario| {
            scenario.name == "get_auto_dream_enabled"
                && scenario.input == "config get autoDreamEnabled"
                && scenario.expected == "autoDreamEnabled"
        }));
    }

    /// 校验区域名称。
    #[test]
    fn e2e_area_names() {
        assert_eq!(E2eArea::Cli.name(), "cli");
        assert_eq!(E2eArea::from_name("cli"), Some(E2eArea::Cli));
        assert_eq!(E2eArea::Tools.name(), "tools");
        assert_eq!(E2eArea::Session.name(), "session");
        assert_eq!(E2eArea::Mcp.name(), "mcp");
        assert_eq!(E2eArea::Permissions.name(), "permissions");
        assert_eq!(E2eArea::TaskAgentTeam.name(), "task_agent_team");
        assert_eq!(E2eArea::BridgeTeleport.name(), "bridge_teleport");
        assert_eq!(
            E2eArea::VoiceBuddyDesktopChrome.name(),
            "voice_buddy_desktop_chrome"
        );
        assert_eq!(E2eArea::I18nLanguage.name(), "i18n_language");
        assert_eq!(E2eArea::BuildRelease.name(), "build_release");
        assert_eq!(E2eArea::from_name("missing"), None);
    }

    /// 校验 E2E 状态名称可以稳定解析。
    #[test]
    fn e2e_status_names() {
        assert_eq!(E2eStatus::Passed.name(), "passed");
        assert_eq!(E2eStatus::from_name("passed"), Some(E2eStatus::Passed));
        assert_eq!(E2eStatus::from_name("timed_out"), Some(E2eStatus::TimedOut));
        assert_eq!(E2eStatus::from_name("unknown"), None);
    }

    /// 校验场景依赖。
    #[test]
    fn e2e_scenario_dependency() {
        let scenario = E2eScenario::new("resume", E2eArea::Session, "input", "output")
            .with_depends_on("create");
        assert_eq!(scenario.depends_on, vec!["create"]);
    }

    /// 校验报告渲染。
    #[test]
    fn suite_report_contains_counts() {
        let mut suite = E2eSuite::new("test-report");
        suite.add_scenario(E2eScenario::new("a", E2eArea::Cli, "input", "ok"));
        suite.add_scenario(E2eScenario::new("b", E2eArea::Cli, "input", "ok"));
        suite.run_all(&["ok", "wrong"]);
        let report = suite.render_report();
        assert!(report.contains("1 passed"));
        assert!(report.contains("1 failed"));
    }

    /// 校验报告中的失败信息。
    #[test]
    fn suite_report_shows_failure_detail() {
        let mut suite = E2eSuite::new("detail");
        suite.add_scenario(E2eScenario::new("x", E2eArea::Cli, "in", "expected"));
        suite.run_all(&["actual"]);
        let report = suite.render_report();
        assert!(report.contains("FAIL"));
        assert!(report.contains("cli:x"));
        assert!(report.contains("actual"));
    }

    /// 校验完整迁移 E2E 矩阵覆盖五个目标域。
    #[test]
    fn full_migration_scenarios_cover_target_areas() {
        let scenarios = required_full_migration_scenarios();
        let areas = scenarios
            .iter()
            .map(|scenario| scenario.area)
            .collect::<std::collections::BTreeSet<_>>();

        assert!(areas.contains(&E2eArea::TaskAgentTeam));
        assert!(areas.contains(&E2eArea::BridgeTeleport));
        assert!(areas.contains(&E2eArea::VoiceBuddyDesktopChrome));
        assert!(areas.contains(&E2eArea::I18nLanguage));
        assert!(areas.contains(&E2eArea::BuildRelease));
        assert!(scenarios.len() >= 10);
    }

    /// 校验缺失 E2E 结果不能通过完整迁移审计。
    #[test]
    fn required_e2e_audit_rejects_missing_results() {
        let scenarios = required_full_migration_scenarios();
        let audit = audit_required_e2e_evidence(&scenarios, &[]);

        assert!(!audit.is_complete());
        assert_eq!(audit.required, scenarios.len());
        assert_eq!(audit.missing.len(), scenarios.len());
        assert!(audit.blockers()[0].contains(&scenarios[0].name));
    }

    /// 校验跳过和失败都不能计入完整迁移完成。
    #[test]
    fn required_e2e_audit_rejects_skipped_and_failed_results() {
        let scenarios = required_full_migration_scenarios();
        let results = vec![
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Skipped,
                actual: String::new(),
                error: None,
                duration: Duration::ZERO,
            },
            E2eScenarioResult {
                name: scenarios[1].name.clone(),
                area: scenarios[1].area,
                status: E2eStatus::Failed,
                actual: "fail".to_string(),
                error: Some("failed".to_string()),
                duration: Duration::ZERO,
            },
        ];

        let audit = audit_required_e2e_evidence(&scenarios[..2], &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.skipped.len(), 1);
        assert_eq!(audit.failed.len(), 1);
        assert!(
            audit
                .blockers()
                .iter()
                .any(|item| item.contains(&scenarios[0].name))
        );
        assert!(
            audit
                .blockers()
                .iter()
                .any(|item| item.contains(&scenarios[1].name))
        );
    }

    /// 校验 failed 结果会把 error 和 blocked evidence 摘要带入完整迁移审计输出。
    #[test]
    fn required_e2e_audit_reports_failed_result_details() {
        let scenario = E2eScenario::new(
            "chrome_native_host_browser_loop",
            E2eArea::VoiceBuddyDesktopChrome,
            "chrome e2e native-host",
            "browser_loop=ok",
        );
        let results = vec![E2eScenarioResult {
            name: scenario.name.clone(),
            area: scenario.area,
            status: E2eStatus::Failed,
            actual: "browser_loop=blocked\nevidence_json=blocked path=target/chrome.json"
                .to_string(),
            error: Some(t("e2e.missingChromeNativeHostBrowserLoopEnv").to_string()),
            duration: Duration::from_millis(3),
        }];

        let audit = audit_required_e2e_evidence(std::slice::from_ref(&scenario), &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.failed.len(), 1);
        assert!(audit.failed[0].contains("POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP"));
        assert!(audit.failed[0].contains("evidence_json=blocked"));
    }

    /// 校验 passed 状态但输出不匹配时仍不能计入完整迁移完成。
    #[test]
    fn required_e2e_audit_rejects_passed_with_wrong_actual_output() {
        let scenarios = required_full_migration_scenarios();
        let results = vec![E2eScenarioResult {
            name: scenarios[0].name.clone(),
            area: scenarios[0].area,
            status: E2eStatus::Passed,
            actual: "wrong-output".to_string(),
            error: None,
            duration: Duration::ZERO,
        }];

        let audit = audit_required_e2e_evidence(&scenarios[..1], &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.passed, 0);
        assert_eq!(audit.failed.len(), 1);
        assert!(audit.failed[0].contains(&scenarios[0].name));
        assert!(audit.failed[0].contains(&scenarios[0].expected));
    }

    /// 校验同一场景追加重跑成功证据后，旧失败记录不会继续阻塞审计。
    #[test]
    fn required_e2e_audit_accepts_later_valid_duplicate_result() {
        let scenarios = required_full_migration_scenarios();
        let results = vec![
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Failed,
                actual: "failed".to_string(),
                error: Some("first run failed".to_string()),
                duration: Duration::ZERO,
            },
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Passed,
                actual: scenarios[0].expected.clone(),
                error: None,
                duration: Duration::ZERO,
            },
        ];

        let audit = audit_required_e2e_evidence(&scenarios[..1], &results);

        assert!(audit.is_complete(), "{:?}", audit.blockers());
        assert_eq!(audit.passed, 1);
    }

    /// 校验同一场景存在错误输出和正确输出时，以真实匹配 expected 的证据为准。
    #[test]
    fn required_e2e_audit_accepts_duplicate_with_matching_actual_output() {
        let scenarios = required_full_migration_scenarios();
        let results = vec![
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Passed,
                actual: "wrong-output".to_string(),
                error: None,
                duration: Duration::ZERO,
            },
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Passed,
                actual: format!("{} with full trace", scenarios[0].expected),
                error: None,
                duration: Duration::ZERO,
            },
        ];

        let audit = audit_required_e2e_evidence(&scenarios[..1], &results);

        assert!(audit.is_complete(), "{:?}", audit.blockers());
        assert_eq!(audit.passed, 1);
    }

    /// 校验重复记录没有任何有效成功证据时仍然被完整迁移审计阻塞。
    #[test]
    fn required_e2e_audit_rejects_duplicate_without_valid_pass() {
        let scenarios = required_full_migration_scenarios();
        let results = vec![
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Skipped,
                actual: String::new(),
                error: None,
                duration: Duration::ZERO,
            },
            E2eScenarioResult {
                name: scenarios[0].name.clone(),
                area: scenarios[0].area,
                status: E2eStatus::Passed,
                actual: "wrong-output".to_string(),
                error: None,
                duration: Duration::ZERO,
            },
        ];

        let audit = audit_required_e2e_evidence(&scenarios[..1], &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.passed, 0);
        assert_eq!(audit.failed.len(), 1);
        assert!(audit.failed[0].contains(&scenarios[0].name));
        assert!(audit.failed[0].contains(&scenarios[0].expected));
    }

    /// 校验只有所有必需场景真实通过时完整迁移 E2E 审计才通过。
    #[test]
    fn required_e2e_audit_accepts_all_passed_results() {
        let scenarios = required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| E2eScenarioResult {
                name: scenario.name.clone(),
                area: scenario.area,
                status: E2eStatus::Passed,
                actual: passed_migration_actual(scenario),
                error: None,
                duration: Duration::ZERO,
            })
            .collect::<Vec<_>>();

        let audit = audit_required_e2e_evidence(&scenarios, &results);

        assert!(audit.is_complete(), "{:?}", audit.blockers());
        assert_eq!(audit.passed, scenarios.len());
        assert!(audit.blockers().is_empty());
    }

    /// 校验外部闭环不能只靠 marker 字符串伪造成完整迁移通过。
    #[test]
    fn required_e2e_audit_rejects_external_marker_without_evidence_summary() {
        let scenarios = required_full_migration_scenarios();
        let scenario = scenarios
            .iter()
            .find(|scenario| scenario.name == "buddy_desktop_notification_loop")
            .unwrap();
        let results = vec![E2eScenarioResult {
            name: scenario.name.clone(),
            area: scenario.area,
            status: E2eStatus::Passed,
            actual: scenario.expected.clone(),
            error: None,
            duration: Duration::ZERO,
        }];

        let audit = audit_required_e2e_evidence(std::slice::from_ref(scenario), &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.passed, 0);
        assert!(audit.failed[0].contains("desktop_notification_evidence=ok"));
    }

    /// 校验外部闭环不能只靠通用 evidence_json=ok 摘要伪造成完整迁移通过。
    #[test]
    fn required_e2e_audit_rejects_external_generic_evidence_summary_only() {
        let scenarios = required_full_migration_scenarios();
        let scenario = scenarios
            .iter()
            .find(|scenario| scenario.name == "chrome_native_host_browser_loop")
            .unwrap();
        let results = vec![E2eScenarioResult {
            name: scenario.name.clone(),
            area: scenario.area,
            status: E2eStatus::Passed,
            actual: format!(
                "{}\nevidence_json=ok path=external-evidence.json",
                scenario.expected
            ),
            error: None,
            duration: Duration::ZERO,
        }];

        let audit = audit_required_e2e_evidence(std::slice::from_ref(scenario), &results);

        assert!(!audit.is_complete());
        assert_eq!(audit.passed, 0);
        assert!(audit.failed[0].contains("chrome_browser_loop_evidence=ok"));
    }

    fn passed_migration_actual(scenario: &E2eScenario) -> String {
        if let Some(token) = required_external_evidence_summary_token(scenario) {
            format!(
                "{}\nevidence_json=ok path=external-evidence.json\n{}",
                scenario.expected, token
            )
        } else {
            scenario.expected.clone()
        }
    }

    /// 校验 E2E 证据 JSONL 可以往返导入导出。
    #[test]
    fn e2e_result_jsonl_roundtrip() {
        let results = vec![
            E2eScenarioResult {
                name: "chrome_native_host_browser_loop".to_string(),
                area: E2eArea::VoiceBuddyDesktopChrome,
                status: E2eStatus::Passed,
                actual: "browser_loop=ok".to_string(),
                error: None,
                duration: Duration::from_millis(42),
            },
            E2eScenarioResult {
                name: "release_cross_platform_signed_publish".to_string(),
                area: E2eArea::BuildRelease,
                status: E2eStatus::Failed,
                actual: "publish=failed".to_string(),
                error: Some("missing signature".to_string()),
                duration: Duration::from_millis(7),
            },
        ];

        let jsonl = render_e2e_result_jsonl(&results);
        let parsed = parse_e2e_result_jsonl(&jsonl).unwrap();

        assert_eq!(parsed, results);
    }

    /// 校验导入的 JSONL 证据可直接进入完整迁移审计。
    #[test]
    fn e2e_result_jsonl_feeds_required_migration_audit() {
        let scenarios = required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| E2eScenarioResult {
                name: scenario.name.clone(),
                area: scenario.area,
                status: E2eStatus::Passed,
                actual: passed_migration_actual(scenario),
                error: None,
                duration: Duration::from_millis(1),
            })
            .collect::<Vec<_>>();
        let jsonl = render_e2e_result_jsonl(&results);
        let parsed = parse_e2e_result_jsonl(&jsonl).unwrap();

        let audit = audit_required_e2e_evidence(&scenarios, &parsed);

        assert!(audit.is_complete(), "{:?}", audit.blockers());
    }

    /// 校验非法 E2E 证据会报告具体字段。
    #[test]
    fn e2e_result_jsonl_rejects_invalid_fields() {
        let missing_name = r#"{"area":"cli","status":"passed","duration_ms":1}"#;
        let error = parse_e2e_result_jsonl(missing_name).unwrap_err();
        assert!(error.to_string().contains("name"));

        let invalid_area = r#"{"name":"x","area":"unknown","status":"passed","duration_ms":1}"#;
        let error = parse_e2e_result_jsonl(invalid_area).unwrap_err();
        assert!(error.to_string().contains("area"));

        let invalid_status = r#"{"name":"x","area":"cli","status":"done","duration_ms":1}"#;
        let error = parse_e2e_result_jsonl(invalid_status).unwrap_err();
        assert!(error.to_string().contains("status"));
    }
}
