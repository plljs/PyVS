//! PoemAI 安全审计与加固。
//!
//! 本 crate 覆盖 secret 检查、路径安全、shell 命令安全、网络安全、
//! 插件权限和命令注入检测。所有审计函数只读取输入，不修改系统。
//!
//! ## 模块概述
//!
//! - [`secret_scan`] - Secret 扫描
//! - [`path_audit`] - 路径安全审计
//! - [`shell_audit`] - Shell 命令安全审计
//! - [`network_audit`] - 网络安全审计

pub mod network_audit;
pub mod path_audit;
pub mod secret_scan;
pub mod shell_audit;

use poem_i18n::{t, t_with_params};
use std::time::{Duration, Instant};

/// 安全风险级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    /// 低风险。
    Low,
    /// 中风险。
    Medium,
    /// 高风险。
    High,
    /// 严重风险。
    Critical,
}

impl RiskLevel {
    /// 返回风险级别名称。
    pub fn name(&self) -> &'static str {
        match self {
            RiskLevel::Low => "low",
            RiskLevel::Medium => "medium",
            RiskLevel::High => "high",
            RiskLevel::Critical => "critical",
        }
    }
}

/// 安全发现。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityFinding {
    /// 范围。
    pub scope: String,
    /// 风险级别。
    pub risk: RiskLevel,
    /// 描述信息。
    pub message: String,
    /// 修复建议。
    pub suggestion: Option<String>,
}

impl SecurityFinding {
    /// 创建安全发现。
    pub fn new(scope: impl Into<String>, risk: RiskLevel, message: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            risk,
            message: message.into(),
            suggestion: None,
        }
    }

    /// 添加修复建议。
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }
}

/// 安全审计器。
#[derive(Debug, Clone)]
pub struct SecurityAuditor {
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
    /// 最低报告风险级别。
    pub min_risk: RiskLevel,
}

impl Default for SecurityAuditor {
    fn default() -> Self {
        Self {
            cancelled: false,
            timeout: Duration::from_secs(2),
            min_risk: RiskLevel::Low,
        }
    }
}

impl SecurityAuditor {
    /// 审计输入文本。
    ///
    /// `inputs` 是待审计的 (范围, 内容) 列表；返回安全发现集合。
    pub fn audit(&self, inputs: &[(&str, &str)]) -> Result<Vec<SecurityFinding>, String> {
        if self.cancelled {
            return Err(t("security.auditCancelled").to_string());
        }
        let started_at = Instant::now();
        let mut findings = Vec::new();
        for (scope, value) in inputs {
            if started_at.elapsed() > self.timeout {
                return Err(t("security.auditTimeout").to_string());
            }
            findings.extend(self.audit_single(scope, value));
        }
        findings.retain(|f| f.risk >= self.min_risk);
        Ok(findings)
    }

    /// 审计单条输入。
    fn audit_single(&self, scope: &str, value: &str) -> Vec<SecurityFinding> {
        let mut findings = Vec::new();
        let lower = value.to_ascii_lowercase();

        // secret 检测
        if lower.contains("token=")
            || lower.contains("secret=")
            || lower.contains("key=")
            || lower.contains("password=")
            || lower.contains("api_key=")
            || lower.contains("authorization: bearer")
        {
            findings.push(
                SecurityFinding::new(scope, RiskLevel::High, "发现疑似 secret 泄露")
                    .with_suggestion("使用环境变量或密钥管理器存储敏感信息"),
            );
        }

        // shell 命令风险
        if scope == "shell" {
            if value.contains("rm -rf") || value.contains("Remove-Item -Recurse") {
                findings.push(
                    SecurityFinding::new(scope, RiskLevel::High, "发现递归删除命令")
                        .with_suggestion("确认删除范围，避免误删重要文件"),
                );
            }
            if value.contains("$()") || value.contains("``") {
                findings.push(
                    SecurityFinding::new(
                        scope,
                        RiskLevel::Medium,
                        "发现命令替换，可能存在注入风险",
                    )
                    .with_suggestion("使用参数化方式传递变量"),
                );
            }
            if value.contains("curl") && value.contains("| sh") {
                findings.push(
                    SecurityFinding::new(scope, RiskLevel::Critical, "发现远程脚本直接执行")
                        .with_suggestion("先下载脚本检查内容再执行"),
                );
            }
        }

        // 网络安全
        if scope == "network" {
            if value.starts_with("http://") {
                findings.push(
                    SecurityFinding::new(scope, RiskLevel::Medium, "发现明文 HTTP 地址")
                        .with_suggestion("使用 HTTPS 替代"),
                );
            }
            if value.contains("0.0.0.0") || value.contains("127.0.0.1") {
                findings.push(SecurityFinding::new(
                    scope,
                    RiskLevel::Low,
                    "发现本地地址绑定",
                ));
            }
        }

        // 路径遍历
        if scope == "path" {
            if value.contains("..") {
                findings.push(
                    SecurityFinding::new(scope, RiskLevel::High, "发现路径遍历序列 '..'")
                        .with_suggestion("使用绝对路径或规范化路径"),
                );
            }
            if value.contains("~") && !value.starts_with("~/") {
                findings.push(SecurityFinding::new(
                    scope,
                    RiskLevel::Low,
                    "发现波浪号路径，可能在远程环境失效",
                ));
            }
        }

        findings
    }

    /// 评估安全策略。
    ///
    /// `input` 是待评估操作；返回值描述是否允许继续。
    pub fn evaluate_policy(&self, input: &SecurityPolicyInput) -> Result<SecurityDecision, String> {
        if self.cancelled {
            return Err(t("security.policyEvaluationCancelled").to_string());
        }
        let mut reasons = Vec::new();

        // workspace 边界检查
        let root = normalize_path_text(&input.workspace_root);
        let target = normalize_path_text(&input.target_path);
        if !target.starts_with(&root) {
            reasons.push(t("security.targetPathExceedsWorkspaceBoundary").to_string());
        }

        // shell 命令检查
        if let Some(command) = &input.shell_command {
            let lower = command.to_ascii_lowercase();
            if lower.contains("rm -rf") || lower.contains("remove-item -recurse") {
                reasons.push(t("security.shellCommandRecursiveDeleteRisk").to_string());
            }
            if lower.contains("curl") && lower.contains("| sh") {
                reasons.push(t("security.shellCommandRemoteScriptRisk").to_string());
            }
        }

        // 网络地址检查
        if let Some(url) = &input.network_url
            && url.starts_with("http://")
        {
            reasons.push(t("security.networkAddressUsesPlaintextHttp").to_string());
        }

        // 插件 ID 检查
        if let Some(plugin_id) = &input.plugin_id {
            if plugin_id.trim().is_empty() {
                reasons.push(t("security.pluginIdCannotBeEmpty").to_string());
            }
            if plugin_id.contains("..") || plugin_id.contains('/') || plugin_id.contains('\\') {
                reasons.push(t("security.pluginIdContainsInvalidChars").to_string());
            }
        }

        Ok(SecurityDecision {
            allowed: reasons.is_empty(),
            reasons,
        })
    }
}

/// 安全策略输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityPolicyInput {
    /// 工作区根目录。
    pub workspace_root: String,
    /// 目标路径。
    pub target_path: String,
    /// Shell 命令。
    pub shell_command: Option<String>,
    /// 网络地址。
    pub network_url: Option<String>,
    /// 插件 ID。
    pub plugin_id: Option<String>,
}

/// 安全策略决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityDecision {
    /// 是否允许继续。
    pub allowed: bool,
    /// 拒绝原因。
    pub reasons: Vec<String>,
}

/// 规范化路径文本。
///
/// `path` 是平台路径文本；返回值统一使用 `/` 并移除末尾分隔符。
fn normalize_path_text(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

/// 脱敏文本。
///
/// `text` 是输入文本；返回值遮盖常见 secret。
pub fn redact(text: &str) -> String {
    let sensitive_prefixes = ["token=", "secret=", "key=", "password=", "api_key="];
    text.split_whitespace()
        .map(|part| {
            let lower = part.to_ascii_lowercase();
            if sensitive_prefixes
                .iter()
                .any(|prefix| lower.starts_with(prefix))
            {
                format!("{}=<redacted>", part.split('=').next().unwrap_or("secret"))
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 检查命令注入风险。
///
/// `command` 是 shell 命令；返回发现的风险列表。
pub fn check_command_injection(command: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    let patterns = vec![
        (";", "分号分隔命令"),
        ("&&", "逻辑与链接命令"),
        ("||", "逻辑或链接命令"),
        ("|", "管道传递"),
        ("$(", "命令替换"),
        ("`", "反引号命令替换"),
        (">/", "重定向到绝对路径"),
    ];
    for (pattern, desc) in patterns {
        if command.contains(pattern) {
            findings.push(SecurityFinding::new(
                "shell",
                RiskLevel::Medium,
                t_with_params(
                    "security.commandContains",
                    &[("desc", desc), ("pattern", pattern)],
                ),
            ));
        }
    }
    findings
}

/// 审计报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    /// 发现列表。
    pub findings: Vec<SecurityFinding>,
    /// 审计耗时。
    pub duration: Duration,
}

impl AuditReport {
    /// 创建审计报告。
    pub fn new(findings: Vec<SecurityFinding>, duration: Duration) -> Self {
        Self { findings, duration }
    }

    /// 获取最高风险级别。
    pub fn highest_risk(&self) -> Option<RiskLevel> {
        self.findings.iter().map(|f| f.risk).max()
    }

    /// 判断是否有高风险发现。
    pub fn has_high_risk(&self) -> bool {
        self.findings.iter().any(|f| f.risk >= RiskLevel::High)
    }

    /// 按风险级别排序。
    pub fn sorted_by_risk(&self) -> Vec<&SecurityFinding> {
        let mut sorted: Vec<&SecurityFinding> = self.findings.iter().collect();
        sorted.sort_by(|a, b| b.risk.cmp(&a.risk));
        sorted
    }

    /// 渲染报告。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Security Audit Report ({} findings, {:?})",
            self.findings.len(),
            self.duration,
        ));
        lines.push(String::new());
        for finding in self.sorted_by_risk() {
            let mut line = format!(
                "  [{}] {}: {}",
                finding.risk.name(),
                finding.scope,
                finding.message,
            );
            if let Some(suggestion) = &finding.suggestion {
                line.push_str(&format!(
                    " ({})",
                    t_with_params("security.suggestion", &[("suggestion", suggestion)])
                ));
            }
            lines.push(line);
        }
        lines.join("\n")
    }
}

/// 运行完整安全审计。
///
/// `inputs` 是待审计的 (范围, 内容) 列表；返回审计报告。
pub fn run_full_audit(inputs: &[(&str, &str)]) -> AuditReport {
    let auditor = SecurityAuditor::default();
    let start = Instant::now();
    let findings = auditor.audit(inputs).unwrap_or_default();
    AuditReport::new(findings, start.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验安全审计发现 secret。
    #[test]
    fn auditor_finds_secret() {
        let auditor = SecurityAuditor::default();
        let findings = auditor
            .audit(&[("secret", "token=abc"), ("network", "http://x")])
            .unwrap();
        assert!(!findings.is_empty());
        assert!(findings.iter().any(|f| f.risk == RiskLevel::High));
        assert!(findings.iter().any(|f| f.risk == RiskLevel::Medium));
    }

    /// 校验脱敏功能。
    #[test]
    fn redact_removes_secrets() {
        assert_eq!(redact("token=abc ok"), "token=<redacted> ok");
        assert_eq!(redact("password=xyz"), "password=<redacted>");
        assert_eq!(redact("safe text"), "safe text");
    }

    /// 校验安全策略拒绝越界路径。
    #[test]
    fn policy_rejects_outside_workspace() {
        let auditor = SecurityAuditor::default();
        let decision = auditor
            .evaluate_policy(&SecurityPolicyInput {
                workspace_root: "D:/work".to_string(),
                target_path: "D:/other/file.txt".to_string(),
                shell_command: None,
                network_url: None,
                plugin_id: None,
            })
            .unwrap();
        assert!(!decision.allowed);
        assert!(!decision.reasons.is_empty());
    }

    /// 校验安全策略拒绝危险 shell 命令。
    #[test]
    fn policy_rejects_dangerous_shell() {
        let auditor = SecurityAuditor::default();
        let decision = auditor
            .evaluate_policy(&SecurityPolicyInput {
                workspace_root: "/work".to_string(),
                target_path: "/work/file.txt".to_string(),
                shell_command: Some("rm -rf /".to_string()),
                network_url: None,
                plugin_id: None,
            })
            .unwrap();
        assert!(!decision.allowed);
    }

    /// 校验取消审计。
    #[test]
    fn cancelled_audit_returns_error() {
        let auditor = SecurityAuditor {
            cancelled: true,
            ..Default::default()
        };
        assert!(auditor.audit(&[("test", "value")]).is_err());
    }

    /// 校验命令注入检测。
    #[test]
    fn command_injection_detection() {
        let findings = check_command_injection("echo hello; rm -rf /");
        assert!(!findings.is_empty());
        let safe = check_command_injection("echo hello");
        assert!(safe.is_empty());
    }

    /// 校验路径遍历检测。
    #[test]
    fn path_traversal_detection() {
        let auditor = SecurityAuditor::default();
        let findings = auditor.audit(&[("path", "../../../etc/passwd")]).unwrap();
        assert!(findings.iter().any(|f| f.risk == RiskLevel::High));
    }

    /// 校验审计报告渲染。
    #[test]
    fn audit_report_renders() {
        let report = run_full_audit(&[("secret", "token=abc"), ("network", "http://x")]);
        let rendered = report.render();
        assert!(rendered.contains("Security Audit Report"));
        assert!(report.has_high_risk());
    }

    /// 校验风险级别排序。
    #[test]
    fn risk_level_ordering() {
        assert!(RiskLevel::Low < RiskLevel::Medium);
        assert!(RiskLevel::Medium < RiskLevel::High);
        assert!(RiskLevel::High < RiskLevel::Critical);
    }

    /// 校验策略拒绝空插件 ID。
    #[test]
    fn policy_rejects_empty_plugin_id() {
        let auditor = SecurityAuditor::default();
        let decision = auditor
            .evaluate_policy(&SecurityPolicyInput {
                workspace_root: "/work".to_string(),
                target_path: "/work/file.txt".to_string(),
                shell_command: None,
                network_url: None,
                plugin_id: Some("  ".to_string()),
            })
            .unwrap();
        assert!(!decision.allowed);
    }
}
