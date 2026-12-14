//! 配置版本迁移。
//!
//! 实现配置文件的版本检测和自动迁移，支持从旧格式升级到当前格式。
//! 每个迁移步骤是独立的，按版本号顺序执行。

mod v1;

use crate::schema::{ConfigError, ProjectConfig};

/// 当前配置版本号。
pub const CURRENT_VERSION: u32 = 1;

/// 迁移记录。
#[derive(Debug, Clone, PartialEq)]
pub struct MigrationRecord {
    /// 迁移前版本。
    pub from_version: u32,
    /// 迁移后版本。
    pub to_version: u32,
    /// 迁移描述。
    pub description: String,
}

/// 检测配置版本。
///
/// `source` 是配置 JSON 文本；返回值是检测到的版本号。
/// 当缺少 version 字段时返回 0（旧版本）。
pub fn detect_version(source: &str) -> u32 {
    let value: serde_json::Value = match serde_json::from_str(source) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    value.get("version").and_then(|v| v.as_u64()).unwrap_or(0) as u32
}

/// 执行配置迁移。
///
/// `source` 是配置 JSON 文本；返回值是迁移后的 JSON 文本和迁移记录列表。
/// 当配置已是最新版本时返回原文本和空记录。
pub fn migrate_config(source: &str) -> Result<(String, Vec<MigrationRecord>), ConfigError> {
    let current_version = detect_version(source);
    if current_version >= CURRENT_VERSION {
        return Ok((source.to_string(), Vec::new()));
    }

    let mut records = Vec::new();
    let mut config_text = source.to_string();

    // v0 → v1：添加 version 字段和默认 permission_mode
    if current_version < 1 {
        let (migrated, record) = v1::migrate_v0_to_v1(&config_text)?;
        config_text = migrated;
        records.push(record);
    }

    Ok((config_text, records))
}

/// 从迁移后的文本解析配置。
///
/// `source` 是迁移后的配置 JSON 文本；返回值是解析后的项目配置。
pub fn parse_migrated_config(source: &str) -> Result<ProjectConfig, ConfigError> {
    ProjectConfig::parse_legacy_json_sample(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验版本检测 - 旧版本（无 version 字段）。
    #[test]
    fn detect_version_legacy() {
        let source = r#"{"language":"zh","api":{"format":"auto"}}"#;
        assert_eq!(detect_version(source), 0);
    }

    /// 校验版本检测 - v1。
    #[test]
    fn detect_version_v1() {
        let source = r#"{"version":1,"language":"zh","api":{"format":"auto"}}"#;
        assert_eq!(detect_version(source), 1);
    }

    /// 校验版本检测 - 无效 JSON。
    #[test]
    fn detect_version_invalid_json() {
        assert_eq!(detect_version("not json"), 0);
    }

    /// 校验迁移 v0 → v1。
    #[test]
    fn migrate_v0_to_v1() {
        let source = r#"{"language":"zh","api":{"format":"auto"}}"#;
        let (migrated, records) = migrate_config(source).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].from_version, 0);
        assert_eq!(records[0].to_version, 1);
        assert!(migrated.contains("\"version\""));
    }

    /// 校验已是最新版本不迁移。
    #[test]
    fn migrate_already_latest() {
        let source = r#"{"version":1,"language":"zh","api":{"format":"auto"}}"#;
        let (migrated, records) = migrate_config(source).unwrap();
        assert!(records.is_empty());
        assert_eq!(migrated, source);
    }

    /// 校验迁移后可以解析。
    #[test]
    fn parse_after_migration() {
        let source = r#"{"language":"zh","api":{"format":"auto"}}"#;
        let (migrated, _) = migrate_config(source).unwrap();
        let config = parse_migrated_config(&migrated).unwrap();
        assert_eq!(config.language, "zh");
    }

    /// 校验 CURRENT_VERSION 常量。
    #[test]
    fn current_version_is_1() {
        assert_eq!(CURRENT_VERSION, 1);
    }
}
