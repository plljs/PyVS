//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：explainer.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限解释。
//!
//! 本模块对齐 TS `utils/permissions/permissionExplainer.ts` 的解释功能。

use poem_i18n::{t, t_with_params};

/// 风险级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    /// 低风险（安全的开发工作流）。
    Low,
    /// 中风险（可恢复的更改）。
    Medium,
    /// 高风险（危险/不可逆操作）。
    High,
}

impl RiskLevel {
    /// 返回风险级别名称。
    pub fn name(self) -> &'static str {
        match self {
            RiskLevel::Low => "LOW",
            RiskLevel::Medium => "MEDIUM",
            RiskLevel::High => "HIGH",
        }
    }

    /// 返回风险级别数值（用于排序）。
    pub fn numeric(self) -> u8 {
        match self {
            RiskLevel::Low => 1,
            RiskLevel::Medium => 2,
            RiskLevel::High => 3,
        }
    }
}

/// 权限解释。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionExplanation {
    /// 风险级别。
    pub risk_level: RiskLevel,
    /// 解释文本。
    pub explanation: String,
    /// 推理过程。
    pub reasoning: String,
    /// 风险描述。
    pub risk: String,
}

/// 权限解释器。
#[derive(Debug, Clone, Default)]
pub struct PermissionExplainer;

impl PermissionExplainer {
    /// 创建权限解释器。
    pub fn new() -> Self {
        Self
    }

    /// 解释 shell 命令。
    pub fn explain_command(&self, command: &str) -> PermissionExplanation {
        let risk_level = self.assess_risk(command);
        let explanation = self.build_explanation(command);
        let reasoning = self.build_reasoning(command);
        let risk = self.build_risk(command, risk_level);

        PermissionExplanation {
            risk_level,
            explanation,
            reasoning,
            risk,
        }
    }

    /// 批量解释命令。
    pub fn explain_commands(&self, commands: &[&str]) -> Vec<PermissionExplanation> {
        commands.iter().map(|c| self.explain_command(c)).collect()
    }

    /// 评估风险级别。
    fn assess_risk(&self, command: &str) -> RiskLevel {
        let lower = command.to_lowercase();

        // 高风险模式
        let high_risk = [
            "rm -rf",
            "rm -r /",
            "mkfs",
            "dd if=",
            "> /dev/",
            "chmod -r 777 /",
            "chown -r",
            "shutdown",
            "reboot",
            "halt",
            "init 0",
            "init 6",
        ];

        for pattern in &high_risk {
            if lower.contains(pattern) {
                return RiskLevel::High;
            }
        }

        // 中风险模式
        let medium_risk = [
            "rm ",
            "mv ",
            "cp ",
            "chmod ",
            "chown ",
            "kill",
            "pkill",
            "apt ",
            "yum ",
            "npm install",
            "pip install",
            "cargo install",
            "sudo",
            "su ",
        ];

        for pattern in &medium_risk {
            if lower.contains(pattern) {
                return RiskLevel::Medium;
            }
        }

        RiskLevel::Low
    }

    fn build_explanation(&self, command: &str) -> String {
        let lower = command.to_lowercase();

        if lower.starts_with("ls") {
            t("permission.explainer.cmd.ls")
        } else if lower.starts_with("cat") || lower.starts_with("type") {
            t("permission.explainer.cmd.cat")
        } else if lower.starts_with("echo") {
            t("permission.explainer.cmd.echo")
        } else if lower.starts_with("cd") {
            t("permission.explainer.cmd.cd")
        } else if lower.starts_with("pwd") {
            t("permission.explainer.cmd.pwd")
        } else if lower.starts_with("mkdir") {
            t("permission.explainer.cmd.mkdir")
        } else if lower.starts_with("touch") {
            t("permission.explainer.cmd.touch")
        } else if lower.starts_with("grep") || lower.starts_with("find") {
            t("permission.explainer.cmd.grep")
        } else if lower.starts_with("git") {
            t("permission.explainer.cmd.git")
        } else if lower.starts_with("cargo") {
            t("permission.explainer.cmd.cargo")
        } else if lower.starts_with("npm") || lower.starts_with("yarn") || lower.starts_with("pnpm")
        {
            t("permission.explainer.cmd.npm")
        } else if lower.starts_with("python") || lower.starts_with("pip") {
            t("permission.explainer.cmd.python")
        } else {
            let cmd = command.split_whitespace().next().unwrap_or(command);
            t_with_params("permission.explainer.cmd.default", &[("cmd", cmd)])
        }
    }

    fn build_reasoning(&self, command: &str) -> String {
        let lower = command.to_lowercase();

        if lower.starts_with("git status")
            || lower.starts_with("git log")
            || lower.starts_with("git diff")
        {
            t("permission.explainer.reason.gitStatus")
        } else if lower.starts_with("git add") || lower.starts_with("git commit") {
            t("permission.explainer.reason.gitCommit")
        } else if lower.starts_with("cargo test") {
            t("permission.explainer.reason.cargoTest")
        } else if lower.starts_with("cargo build") || lower.starts_with("cargo check") {
            t("permission.explainer.reason.cargoBuild")
        } else if lower.starts_with("ls") || lower.starts_with("dir") {
            t("permission.explainer.reason.ls")
        } else if lower.starts_with("cat") || lower.starts_with("type") {
            t("permission.explainer.reason.cat")
        } else {
            t("permission.explainer.reason.default")
        }
    }

    fn build_risk(&self, command: &str, level: RiskLevel) -> String {
        match level {
            RiskLevel::Low => t("permission.explainer.risk.low"),
            RiskLevel::Medium => {
                let cmd = command.split_whitespace().next().unwrap_or("");
                t_with_params("permission.explainer.risk.medium", &[("cmd", cmd)])
            }
            RiskLevel::High => {
                let cmd = command.split_whitespace().next().unwrap_or("");
                t_with_params("permission.explainer.risk.high", &[("cmd", cmd)])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explainer_low_risk() {
        let explainer = PermissionExplainer::new();
        let explanation = explainer.explain_command("ls -la");
        assert_eq!(explanation.risk_level, RiskLevel::Low);
    }

    #[test]
    fn explainer_medium_risk() {
        let explainer = PermissionExplainer::new();
        let explanation = explainer.explain_command("rm file.txt");
        assert_eq!(explanation.risk_level, RiskLevel::Medium);
    }

    #[test]
    fn explainer_high_risk() {
        let explainer = PermissionExplainer::new();
        let explanation = explainer.explain_command("rm -rf /");
        assert_eq!(explanation.risk_level, RiskLevel::High);
    }

    #[test]
    fn risk_level_ordering() {
        assert!(RiskLevel::Low < RiskLevel::Medium);
        assert!(RiskLevel::Medium < RiskLevel::High);
    }

    #[test]
    fn batch_explain() {
        let explainer = PermissionExplainer::new();
        let explanations = explainer.explain_commands(&["ls", "rm file", "rm -rf /"]);
        assert_eq!(explanations.len(), 3);
        assert_eq!(explanations[0].risk_level, RiskLevel::Low);
        assert_eq!(explanations[1].risk_level, RiskLevel::Medium);
        assert_eq!(explanations[2].risk_level, RiskLevel::High);
    }
}
