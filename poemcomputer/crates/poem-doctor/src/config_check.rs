//! 配置文件检查模块。
//!
//! 检查配置文件是否存在、格式是否合法、字段是否完整。

use crate::{DoctorCheck, DoctorStatus};
use poem_i18n::{t, t_with_params};

/// 配置检查器。
///
/// 负责检查配置文件的各项指标。
pub struct ConfigChecker {
    /// 配置文件路径。
    pub config_path: String,
    /// 必需字段列表。
    pub required_fields: Vec<String>,
}

impl ConfigChecker {
    /// 创建配置检查器。
    ///
    /// `config_path` 是配置文件路径。
    pub fn new(config_path: impl Into<String>) -> Self {
        Self {
            config_path: config_path.into(),
            required_fields: vec!["version".to_string(), "model".to_string()],
        }
    }

    /// 添加必需字段。
    ///
    /// `field` 是字段名称。
    pub fn require_field(&mut self, field: impl Into<String>) {
        self.required_fields.push(field.into());
    }

    /// 检查配置文件是否存在。
    pub fn check_exists(&self) -> DoctorCheck {
        let path = std::path::Path::new(&self.config_path);
        if path.exists() {
            DoctorCheck::new(
                "config",
                t("doctor.config.fileExists"),
                DoctorStatus::Ok,
                t_with_params("doctor.config.found", &[("path", &self.config_path)]),
            )
        } else {
            DoctorCheck::new(
                "config",
                t("doctor.config.fileExists"),
                DoctorStatus::Warn,
                t_with_params("doctor.config.notFound", &[("path", &self.config_path)]),
            )
            .with_suggestion(t("doctor.config.runInitHint"))
        }
    }

    /// 检查配置文件是否可读。
    pub fn check_readable(&self) -> DoctorCheck {
        let path = std::path::Path::new(&self.config_path);
        if !path.exists() {
            return DoctorCheck::new(
                "config",
                t("doctor.config.fileReadable"),
                DoctorStatus::Skipped,
                t("doctor.config.skipReadableNotExists"),
            );
        }
        match std::fs::read_to_string(path) {
            Ok(_) => DoctorCheck::new(
                "config",
                t("doctor.config.fileReadable"),
                DoctorStatus::Ok,
                t("doctor.config.readableOk"),
            ),
            Err(e) => DoctorCheck::new(
                "config",
                t("doctor.config.fileReadable"),
                DoctorStatus::Error,
                t_with_params("doctor.config.readFailed", &[("error", &e.to_string())]),
            )
            .with_suggestion(t("doctor.config.checkFilePermissions")),
        }
    }

    /// 检查配置文件格式。
    ///
    /// 尝试解析为 TOML 或 JSON 格式。
    pub fn check_format(&self) -> DoctorCheck {
        let path = std::path::Path::new(&self.config_path);
        if !path.exists() {
            return DoctorCheck::new(
                "config",
                t("doctor.config.fileFormat"),
                DoctorStatus::Skipped,
                t("doctor.config.skipFormatNotExists"),
            );
        }
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => {
                return DoctorCheck::new(
                    "config",
                    t("doctor.config.fileFormat"),
                    DoctorStatus::Skipped,
                    t("doctor.config.cannotReadFile"),
                );
            }
        };
        // 尝试解析为 JSON
        if serde_json::from_str::<serde_json::Value>(&content).is_ok() {
            return DoctorCheck::new(
                "config",
                t("doctor.config.fileFormat"),
                DoctorStatus::Ok,
                t("doctor.config.jsonValid"),
            );
        }
        // 尝试解析为 TOML
        if content.parse::<toml::Value>().is_ok() {
            return DoctorCheck::new(
                "config",
                t("doctor.config.fileFormat"),
                DoctorStatus::Ok,
                t("doctor.config.tomlValid"),
            );
        }
        DoctorCheck::new(
            "config",
            t("doctor.config.fileFormat"),
            DoctorStatus::Error,
            t("doctor.config.parseFailed"),
        )
        .with_suggestion(t("doctor.config.checkSyntax"))
    }

    /// 执行所有配置检查。
    pub fn run_all(&self) -> Vec<DoctorCheck> {
        vec![
            self.check_exists(),
            self.check_readable(),
            self.check_format(),
        ]
    }
}

/// 简单的配置字段验证（不依赖外部 crate）。
///
/// `content` 是配置文件内容；`required_fields` 是必需字段列表。
/// 返回缺失的字段列表。
pub fn find_missing_fields(content: &str, required_fields: &[String]) -> Vec<String> {
    let mut missing = Vec::new();
    for field in required_fields {
        // 简单检查字段名是否出现在内容中
        if !content.contains(field) {
            missing.push(field.clone());
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验配置检查器创建。
    #[test]
    fn config_checker_creation() {
        let checker = ConfigChecker::new("/tmp/config.json");
        assert_eq!(checker.config_path, "/tmp/config.json");
        assert!(!checker.required_fields.is_empty());
    }

    /// 校验缺失字段检测。
    #[test]
    fn missing_fields_detection() {
        let content = r#"{"version": "1.0"}"#;
        let required = vec!["version".to_string(), "model".to_string()];
        let missing = find_missing_fields(content, &required);
        assert!(missing.contains(&"model".to_string()));
        assert!(!missing.contains(&"version".to_string()));
    }

    /// 校验不存在文件的检查。
    #[test]
    fn check_nonexistent_file() {
        let checker = ConfigChecker::new("/nonexistent/path/config.json");
        let check = checker.check_exists();
        assert_eq!(check.status, DoctorStatus::Warn);
    }
}
