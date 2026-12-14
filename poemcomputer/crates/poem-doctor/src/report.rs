//! 诊断报告生成模块。
//!
//! 汇总所有检查结果，输出格式化报告。

use crate::{DoctorReport, DoctorStatus};
use poem_i18n::{t, t_with_params};

/// 报告格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportFormat {
    /// 纯文本格式。
    Plain,
    /// Markdown 格式。
    Markdown,
    /// JSON 格式。
    Json,
}

/// 报告生成器。
///
/// 将检查结果格式化为可读报告。
pub struct ReportGenerator {
    /// 报告格式。
    pub format: ReportFormat,
    /// 是否显示通过的检查。
    pub show_passed: bool,
    /// 是否显示修复建议。
    pub show_suggestions: bool,
}

impl ReportGenerator {
    /// 创建报告生成器。
    ///
    /// `format` 是输出格式。
    pub fn new(format: ReportFormat) -> Self {
        Self {
            format,
            show_passed: true,
            show_suggestions: true,
        }
    }

    /// 设置是否显示通过的检查。
    pub fn with_show_passed(mut self, show: bool) -> Self {
        self.show_passed = show;
        self
    }

    /// 设置是否显示修复建议。
    pub fn with_show_suggestions(mut self, show: bool) -> Self {
        self.show_suggestions = show;
        self
    }

    /// 生成报告。
    ///
    /// `report` 是 Doctor 报告。
    pub fn generate(&self, report: &DoctorReport) -> String {
        match self.format {
            ReportFormat::Plain => self.generate_plain(report),
            ReportFormat::Markdown => self.generate_markdown(report),
            ReportFormat::Json => self.generate_json(report),
        }
    }

    /// 生成纯文本报告。
    fn generate_plain(&self, report: &DoctorReport) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Doctor Report ({} checks, {} errors, {} warnings)",
            report.checks.len(),
            report.error_count(),
            report.warn_count()
        ));
        lines.push(String::new());

        let mut current_category = String::new();
        for check in &report.checks {
            if !self.show_passed && check.status == DoctorStatus::Ok {
                continue;
            }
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
            if self.show_suggestions
                && let Some(suggestion) = &check.suggestion
            {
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

        if report.all_passed() {
            lines.push(String::new());
            lines.push(t("doctor.report.allPassed"));
        }

        lines.join("\n")
    }

    /// 生成 Markdown 报告。
    fn generate_markdown(&self, report: &DoctorReport) -> String {
        let mut lines = Vec::new();
        lines.push("# Doctor Report".to_string());
        lines.push(String::new());
        lines.push(format!(
            "- {}: {}",
            t("doctor.report.mdTotal"),
            report.checks.len()
        ));
        lines.push(format!(
            "- {}: {}",
            t("doctor.report.mdErrors"),
            report.error_count()
        ));
        lines.push(format!(
            "- {}: {}",
            t("doctor.report.mdWarnings"),
            report.warn_count()
        ));
        lines.push(String::new());

        let mut current_category = String::new();
        for check in &report.checks {
            if !self.show_passed && check.status == DoctorStatus::Ok {
                continue;
            }
            if check.category != current_category {
                current_category = check.category.clone();
                lines.push(format!("## {}", current_category));
                lines.push(String::new());
            }
            let icon = match check.status {
                DoctorStatus::Ok => "✅",
                DoctorStatus::Warn => "⚠️",
                DoctorStatus::Error => "❌",
                DoctorStatus::Skipped => "⏭️",
            };
            let mut line = format!("- {} **{}**: {}", icon, check.name, check.message);
            if self.show_suggestions
                && let Some(suggestion) = &check.suggestion
            {
                line.push_str(&format!(
                    " — *{}*",
                    t_with_params("doctor.report.suggestionMd", &[("suggestion", suggestion)])
                ));
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    /// 生成 JSON 报告。
    fn generate_json(&self, report: &DoctorReport) -> String {
        let checks: Vec<String> = report
            .checks
            .iter()
            .map(|c| {
                let suggestion = c
                    .suggestion
                    .as_ref()
                    .map(|s| format!(",\"suggestion\":\"{}\"", escape_json(s)))
                    .unwrap_or_default();
                format!(
                    r#"{{"category":"{}","name":"{}","status":"{}","message":"{}"{}}}"#,
                    escape_json(&c.category),
                    escape_json(&c.name),
                    c.status.icon(),
                    escape_json(&c.message),
                    suggestion
                )
            })
            .collect();
        format!(
            r#"{{"total":{},"errors":{},"warnings":{},"checks":[{}]}}"#,
            report.checks.len(),
            report.error_count(),
            report.warn_count(),
            checks.join(",")
        )
    }
}

/// JSON 字符串转义。
fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// 生成快速摘要（单行）。
pub fn quick_summary(report: &DoctorReport) -> String {
    if report.all_passed() {
        t("doctor.report.summaryAllPassed")
    } else {
        t_with_params(
            "doctor.report.summaryCounts",
            &[
                ("errors", &report.error_count().to_string()),
                ("warnings", &report.warn_count().to_string()),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DoctorCheck;

    /// 校验纯文本报告生成。
    #[test]
    fn plain_report_generation() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        report.add_check(DoctorCheck::new("a", "a2", DoctorStatus::Warn, "warn"));
        let generator = ReportGenerator::new(ReportFormat::Plain);
        let output = generator.generate(&report);
        assert!(output.contains("Doctor Report"));
        assert!(output.contains("ok"));
        assert!(output.contains("warn"));
    }

    /// 校验 Markdown 报告生成。
    #[test]
    fn markdown_report_generation() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        let generator = ReportGenerator::new(ReportFormat::Markdown);
        let output = generator.generate(&report);
        assert!(output.contains("# Doctor Report"));
        assert!(output.contains("✅"));
    }

    /// 校验 JSON 报告生成。
    #[test]
    fn json_report_generation() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        let generator = ReportGenerator::new(ReportFormat::Json);
        let output = generator.generate(&report);
        assert!(output.contains("\"total\":1"));
        assert!(output.contains("\"status\":\"ok\""));
    }

    /// 校验隐藏通过检查。
    #[test]
    fn hide_passed_checks() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        report.add_check(DoctorCheck::new("a", "a2", DoctorStatus::Warn, "warn"));
        let generator = ReportGenerator::new(ReportFormat::Plain).with_show_passed(false);
        let output = generator.generate(&report);
        assert!(!output.contains("ok"));
        assert!(output.contains("warn"));
    }

    /// 校验快速摘要。
    #[test]
    fn quick_summary_format() {
        let mut report = DoctorReport::new();
        report.add_check(DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"));
        assert_eq!(quick_summary(&report), t("doctor.report.summaryAllPassed"));

        report.add_check(DoctorCheck::new("a", "a2", DoctorStatus::Error, "err"));
        assert!(!quick_summary(&report).is_empty());
    }
}
