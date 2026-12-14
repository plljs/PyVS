//! PoemAI Doctor 诊断与帮助系统。
//!
//! 本 crate 覆盖版本检查、配置验证、路径校验、API 地址格式、MCP 状态、
//! 权限检查和终端能力检测。所有检查项只读取状态，不修改系统。
//!
//! ## 模块概述
//!
//! - [`checks`] - 诊断检查项定义和注册表
//! - [`config_check`] - 配置文件检查
//! - [`path_check`] - 路径检查
//! - [`version_check`] - 版本检查
//! - [`platform_check`] - 平台检查
//! - [`report`] - 诊断报告生成

pub mod checks;
pub mod config_check;
pub mod path_check;
pub mod platform_check;
pub mod report;
pub mod version_check;

use poem_i18n::{t, t_with_params};

/// Doctor 检查状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorStatus {
    /// 通过。
    Ok,
    /// 警告。
    Warn,
    /// 失败。
    Error,
    /// 跳过（不适用）。
    Skipped,
}

impl DoctorStatus {
    /// 返回状态图标。
    pub fn icon(&self) -> &'static str {
        match self {
            DoctorStatus::Ok => "ok",
            DoctorStatus::Warn => "warn",
            DoctorStatus::Error => "error",
            DoctorStatus::Skipped => "skip",
        }
    }
}

/// Doctor 检查项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    /// 检查类别。
    pub category: String,
    /// 检查名称。
    pub name: String,
    /// 状态。
    pub status: DoctorStatus,
    /// 说明信息。
    pub message: String,
    /// 修复建议（可选）。
    pub suggestion: Option<String>,
}

impl DoctorCheck {
    /// 创建检查项。
    ///
    /// `category` 是类别；`name` 是名称；`status` 是状态；`message` 是说明。
    pub fn new(
        category: impl Into<String>,
        name: impl Into<String>,
        status: DoctorStatus,
        message: impl Into<String>,
    ) -> Self {
        Self {
            category: category.into(),
            name: name.into(),
            status,
            message: message.into(),
            suggestion: None,
        }
    }

    /// 添加修复建议。
    ///
    /// `suggestion` 是修复建议文本。
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }
}

/// Doctor 报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    /// 检查项集合。
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    /// 创建空报告。
    pub fn new() -> Self {
        Self { checks: Vec::new() }
    }

    /// 添加检查项。
    ///
    /// `check` 是检查结果。
    pub fn add_check(&mut self, check: DoctorCheck) {
        self.checks.push(check);
    }

    /// 获取失败检查数量。
    pub fn error_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DoctorStatus::Error)
            .count()
    }

    /// 获取警告检查数量。
    pub fn warn_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DoctorStatus::Warn)
            .count()
    }

    /// 判断是否全部通过。
    pub fn all_passed(&self) -> bool {
        self.checks
            .iter()
            .all(|c| c.status == DoctorStatus::Ok || c.status == DoctorStatus::Skipped)
    }

    /// 渲染报告。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Doctor Report ({} checks, {} errors, {} warnings)",
            self.checks.len(),
            self.error_count(),
            self.warn_count()
        ));
        lines.push(String::new());
        let mut current_category = String::new();
        for check in &self.checks {
            if check.category != current_category {
                current_category = check.category.clone();
                lines.push(format!("[{}]", current_category));
            }
            let mut line = format!(
                "  {} {}: {}",
                check.status.icon(),
                check.name,
                check.message
            );
            if let Some(suggestion) = &check.suggestion {
                line.push_str(&format!(
                    " ({})",
                    t_with_params(
                        "doctor.report.suggestionInline",
                        &[("suggestion", suggestion)]
                    )
                ));
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    /// 创建快照报告（用于测试基线）。
    pub fn snapshot() -> Self {
        let mut report = Self::new();
        report.add_check(DoctorCheck::new(
            "config",
            t("doctor.snapshot.configName"),
            DoctorStatus::Ok,
            t("doctor.snapshot.configLoaded"),
        ));
        report.add_check(DoctorCheck::new(
            "tools",
            t("doctor.snapshot.toolsName"),
            DoctorStatus::Ok,
            t("doctor.snapshot.toolsAllAvailable"),
        ));
        report
    }
}

impl Default for DoctorReport {
    fn default() -> Self {
        Self::new()
    }
}

/// 检查配置文件。
///
/// `config_path` 是配置文件路径；返回检查结果。该函数只读取文件，不修改。
pub fn check_config(config_path: &str) -> DoctorCheck {
    let path = std::path::Path::new(config_path);
    if path.exists() {
        DoctorCheck::new(
            "config",
            t("doctor.config.configFileName"),
            DoctorStatus::Ok,
            t("doctor.config.configFileFound"),
        )
    } else {
        DoctorCheck::new(
            "config",
            t("doctor.config.configFileName"),
            DoctorStatus::Warn,
            t("doctor.config.configFileNotFoundDefault"),
        )
        .with_suggestion(t("doctor.config.runInitHint"))
    }
}

/// 检查版本兼容性。
///
/// `current` 是当前版本；`minimum` 是最低要求版本；返回检查结果。
pub fn check_version(current: &str, minimum: &str) -> DoctorCheck {
    if version_gte(current, minimum) {
        DoctorCheck::new(
            "version",
            t("doctor.version.checkName"),
            DoctorStatus::Ok,
            format!("{} >= {}", current, minimum),
        )
    } else {
        DoctorCheck::new(
            "version",
            t("doctor.version.checkName"),
            DoctorStatus::Error,
            format!("{} < {}", current, minimum),
        )
        .with_suggestion(t_with_params(
            "doctor.version.upgradeSuggestion",
            &[("version", minimum)],
        ))
    }
}

/// 简单版本号比较（major.minor.patch）。
///
/// `a` 和 `b` 是语义化版本字符串；返回 `a >= b`。
fn version_gte(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let parts: Vec<u32> = s.split('.').filter_map(|p| p.parse().ok()).collect();
        (
            parts.first().copied().unwrap_or(0),
            parts.get(1).copied().unwrap_or(0),
            parts.get(2).copied().unwrap_or(0),
        )
    };
    let (a_major, a_minor, a_patch) = parse(a);
    let (b_major, b_minor, b_patch) = parse(b);
    a_major > b_major
        || (a_major == b_major && a_minor > b_minor)
        || (a_major == b_major && a_minor == b_minor && a_patch >= b_patch)
}

/// 检查终端能力。
///
/// `width` 是终端宽度；`height` 是终端高度；返回检查结果。
pub fn check_terminal(width: u16, height: u16) -> DoctorCheck {
    if width >= 80 && height >= 24 {
        DoctorCheck::new(
            "terminal",
            t("doctor.terminal.sizeName"),
            DoctorStatus::Ok,
            format!("{}x{}", width, height),
        )
    } else if width < 80 {
        DoctorCheck::new(
            "terminal",
            t("doctor.terminal.sizeName"),
            DoctorStatus::Warn,
            t_with_params(
                "doctor.terminal.widthInsufficient",
                &[("width", &width.to_string())],
            ),
        )
        .with_suggestion(t("doctor.terminal.increaseWidth"))
    } else {
        DoctorCheck::new(
            "terminal",
            t("doctor.terminal.sizeName"),
            DoctorStatus::Warn,
            t_with_params(
                "doctor.terminal.heightInsufficient",
                &[("height", &height.to_string())],
            ),
        )
        .with_suggestion(t("doctor.terminal.increaseHeight"))
    }
}

/// 检查路径可达性。
///
/// `path` 是目标路径；返回检查结果。该函数只检查路径存在性。
pub fn check_path(path: &str) -> DoctorCheck {
    let p = std::path::Path::new(path);
    if p.exists() {
        DoctorCheck::new(
            "path",
            t("doctor.path.checkName"),
            DoctorStatus::Ok,
            t_with_params("doctor.path.reachable", &[("path", path)]),
        )
    } else {
        DoctorCheck::new(
            "path",
            t("doctor.path.checkName"),
            DoctorStatus::Warn,
            t_with_params("doctor.path.notExists", &[("path", path)]),
        )
    }
}

/// 检查 API 地址格式。
///
/// `endpoint` 是 API 地址；返回检查结果。
/// 该函数不执行网络连通性探测，只检查 URL 格式和明文 HTTP 风险。
pub fn check_api_format(endpoint: &str) -> DoctorCheck {
    if endpoint.starts_with("https://") || endpoint.starts_with("http://") {
        if endpoint.starts_with("https://") {
            DoctorCheck::new(
                "api",
                t("doctor.api.formatName"),
                DoctorStatus::Ok,
                t("doctor.api.validHttps"),
            )
        } else {
            DoctorCheck::new(
                "api",
                t("doctor.api.formatName"),
                DoctorStatus::Warn,
                t("doctor.api.validPlainHttp"),
            )
            .with_suggestion(t("doctor.api.useHttpsHint"))
        }
    } else {
        DoctorCheck::new(
            "api",
            t("doctor.api.formatName"),
            DoctorStatus::Error,
            t("doctor.api.invalidFormat"),
        )
    }
}

/// 检查 MCP 服务器配置。
///
/// `server_count` 是已配置的 MCP 服务器数量；返回检查结果。
pub fn check_mcp_servers(server_count: usize) -> DoctorCheck {
    if server_count > 0 {
        DoctorCheck::new(
            "mcp",
            t("doctor.mcp.serverName"),
            DoctorStatus::Ok,
            t_with_params(
                "doctor.mcp.configured",
                &[("count", &server_count.to_string())],
            ),
        )
    } else {
        DoctorCheck::new(
            "mcp",
            t("doctor.mcp.serverName"),
            DoctorStatus::Skipped,
            t("doctor.mcp.notConfigured"),
        )
    }
}

/// 渲染帮助文本。
pub fn help_text() -> String {
    vec![
        t("doctor.help.title"),
        String::new(),
        t("doctor.help.usageHeader"),
        t("doctor.help.usageLine"),
        String::new(),
        t("doctor.help.commandsHeader"),
        t("doctor.help.cmdDoctor"),
        t("doctor.help.cmdConfig"),
        t("doctor.help.cmdSession"),
        t("doctor.help.cmdHelp"),
        t("doctor.help.cmdQuit"),
        String::new(),
        t("doctor.help.optionsHeader"),
        t("doctor.help.optVersion"),
        t("doctor.help.optVerbose"),
        t("doctor.help.optConfig"),
    ]
    .join("\n")
}

/// 渲染迁移说明。
///
/// `from` 是源版本/平台；`to` 是目标版本/平台。
pub fn migration_note(from: &str, to: &str) -> String {
    t_with_params("doctor.migration.note", &[("from", from), ("to", to)])
}

/// 解释错误代码。
///
/// `code` 是错误代码；返回人类可读的解释。
pub fn explain_error(code: &str) -> String {
    match code {
        "permission-denied" => t("doctor.explain.permissionDenied"),
        "timeout" => t("doctor.explain.timeout"),
        "rate-limit" => t("doctor.explain.rateLimit"),
        "invalid-config" => t("doctor.explain.invalidConfig"),
        "tool-not-found" => t("doctor.explain.toolNotFound"),
        "model-not-available" => t("doctor.explain.modelNotAvailable"),
        other => t_with_params("doctor.explain.unknown", &[("code", other)]),
    }
}

/// 运行完整诊断。
///
/// `config_path` 是配置文件路径；`api_endpoint` 是 API 地址；
/// `terminal_width` 和 `terminal_height` 是终端尺寸；
/// `mcp_server_count` 是 MCP 服务器数量。
/// 返回完整 Doctor 报告。
pub fn run_diagnosis(
    config_path: &str,
    api_endpoint: &str,
    terminal_width: u16,
    terminal_height: u16,
    mcp_server_count: usize,
) -> DoctorReport {
    let mut report = DoctorReport::new();
    report.add_check(check_config(config_path));
    report.add_check(check_version(env!("CARGO_PKG_VERSION"), "0.1.0"));
    report.add_check(check_terminal(terminal_width, terminal_height));
    report.add_check(check_path(config_path));
    report.add_check(check_api_format(api_endpoint));
    report.add_check(check_mcp_servers(mcp_server_count));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 Doctor 报告统计。
    #[test]
    fn doctor_report_counts() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        report.add_check(DoctorCheck::new("a", "a2", DoctorStatus::Warn, "warn"));
        report.add_check(DoctorCheck::new("b", "b1", DoctorStatus::Error, "err"));
        assert_eq!(report.error_count(), 1);
        assert_eq!(report.warn_count(), 1);
        assert!(!report.all_passed());
    }

    /// 校验版本比较。
    #[test]
    fn version_comparison() {
        assert!(version_gte("1.0.0", "0.9.0"));
        assert!(version_gte("1.0.1", "1.0.0"));
        assert!(!version_gte("0.9.0", "1.0.0"));
        assert!(version_gte("1.0.0", "1.0.0"));
    }

    /// 校验终端检查。
    #[test]
    fn terminal_check_sizes() {
        assert_eq!(check_terminal(120, 40).status, DoctorStatus::Ok);
        assert_eq!(check_terminal(40, 24).status, DoctorStatus::Warn);
        assert_eq!(check_terminal(80, 10).status, DoctorStatus::Warn);
    }

    /// 校验 API 格式检查。
    #[test]
    fn api_format_check() {
        let https = check_api_format("https://api.example.com");
        assert_eq!(https.status, DoctorStatus::Ok);
        assert_eq!(https.name, t("doctor.api.formatName"));
        assert_eq!(https.message, t("doctor.api.validHttps"));

        let http = check_api_format("http://api.example.com");
        assert_eq!(http.status, DoctorStatus::Warn);
        assert_eq!(http.message, t("doctor.api.validPlainHttp"));

        assert_eq!(
            check_api_format("ftp://invalid").status,
            DoctorStatus::Error
        );
    }

    /// 校验帮助文本包含关键命令。
    #[test]
    fn help_text_contains_commands() {
        let text = help_text();
        assert!(text.contains("/doctor"));
        assert!(text.contains("/config"));
        assert!(text.contains("/session"));
    }

    /// 校验错误解释覆盖。
    #[test]
    fn error_explanations_cover_common_codes() {
        assert_eq!(
            explain_error("permission-denied"),
            t("doctor.explain.permissionDenied")
        );
        assert_eq!(explain_error("timeout"), t("doctor.explain.timeout"));
        assert_eq!(explain_error("rate-limit"), t("doctor.explain.rateLimit"));
        assert_eq!(
            explain_error("unknown-code"),
            t_with_params("doctor.explain.unknown", &[("code", "unknown-code")])
        );
    }

    /// 校验迁移说明格式。
    #[test]
    fn migration_note_format() {
        let note = migration_note("node", "rust");
        assert!(note.contains("node"));
        assert!(note.contains("rust"));
    }

    /// 校验完整诊断输出。
    #[test]
    fn run_diagnosis_produces_report() {
        let report = run_diagnosis("/tmp/config.json", "https://api.example.com", 120, 40, 2);
        assert!(!report.checks.is_empty());
        assert!(report.render().contains("Doctor Report"));
    }

    /// 校验快照报告基线。
    #[test]
    fn snapshot_report_is_stable() {
        let report = DoctorReport::snapshot();
        assert!(report.all_passed());
        assert!(report.render().contains(&t("doctor.snapshot.configName")));
    }
}
