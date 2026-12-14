//! V0 → V1 迁移。
//!
//! 为旧配置添加 version 字段和默认 permission_mode。

use super::MigrationRecord;
use crate::schema::ConfigError;
use poem_i18n::{t, t_with_params};

/// 执行 v0 → v1 迁移。
///
/// `source` 是旧配置 JSON 文本；返回值是迁移后的 JSON 文本和迁移记录。
pub fn migrate_v0_to_v1(source: &str) -> Result<(String, MigrationRecord), ConfigError> {
    let mut value: serde_json::Value =
        serde_json::from_str(source).map_err(|e| ConfigError::InvalidField {
            field: "json".to_string(),
            reason: t_with_params(
                "config.errors.jsonParseFailed",
                &[("error", &e.to_string())],
            ),
        })?;

    // 添加 version 字段
    value
        .as_object_mut()
        .ok_or_else(|| ConfigError::InvalidField {
            field: "json".to_string(),
            reason: t_with_params("config.errors.rootMustBeObject", &[]),
        })?
        .insert("version".to_string(), serde_json::Value::from(1));

    // 确保 permission_mode 存在
    if value.get("permissionMode").is_none() {
        // 根对象已在上面验证。保持可变访问显式，以便
        // 格式错误的未来 Values 仍然返回类型化的配置错误。
        let object = value
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: "json".to_string(),
                reason: t_with_params("config.errors.rootMustBeObject", &[]),
            })?;
        object.insert("permissionMode".to_string(), serde_json::Value::from("ask"));
    }

    let migrated = serde_json::to_string_pretty(&value).map_err(|e| ConfigError::InvalidField {
        field: "json".to_string(),
        reason: t_with_params(
            "config.errors.jsonSerializeFailed",
            &[("error", &e.to_string())],
        ),
    })?;

    let record = MigrationRecord {
        from_version: 0,
        to_version: 1,
        description: t("config.migrationAddVersionAndPermissionMode").to_string(),
    };

    Ok((migrated, record))
}
