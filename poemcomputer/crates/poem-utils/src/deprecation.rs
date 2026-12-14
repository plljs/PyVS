//! 模型废弃警告模块。
//!
//! 提供已废弃模型的检测和警告机制。
//! 参考 TS utils/model/deprecation.ts 的设计。
//!
//! 设计原则：
//! - **真实的废弃数据**：来自 TS 源码和 Anthropic 官方公告
//! - **明确的迁移路径**：每个废弃模型都有推荐替代
//! - **分级警告**：Warning（即将废弃）/ Migrate（应立即迁移）/ Sunset（已下线）

use poem_i18n::{t, t_with_params};

/// 废弃级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeprecationLevel {
    /// 警告：即将废弃，但仍可用。
    Warning,
    /// 迁移：应立即迁移到替代模型。
    Migrate,
    /// 下线：已停止服务。
    Sunset,
}

impl std::fmt::Display for DeprecationLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Warning => write!(f, "{}", t("deprecation.warning")),
            Self::Migrate => write!(f, "{}", t("deprecation.migrate")),
            Self::Sunset => write!(f, "{}", t("deprecation.sunset")),
        }
    }
}

/// 废弃模型信息。
#[derive(Debug, Clone)]
pub struct DeprecationInfo {
    /// 模型 ID。
    pub model_id: &'static str,
    /// 模型显示名称。
    pub model_name: &'static str,
    /// 废弃日期（各 provider 可能不同）。
    pub sunset_dates: &'static [(&'static str, &'static str)],
    /// 推荐替代模型。
    pub replacement: &'static str,
    /// 废弃级别。
    pub level: DeprecationLevel,
}

impl DeprecationInfo {
    /// 获取默认废弃日期（firstParty）。
    pub fn default_sunset_date(&self) -> &'static str {
        self.sunset_dates
            .iter()
            .find(|(provider, _)| *provider == "firstParty")
            .map(|(_, date)| *date)
            .unwrap_or("unknown")
    }

    /// 获取指定 provider 的废弃日期。
    pub fn sunset_date_for(&self, provider: &str) -> Option<&'static str> {
        self.sunset_dates
            .iter()
            .find(|(p, _)| *p == provider)
            .map(|(_, date)| *date)
    }

    /// 生成警告消息。
    pub fn warning_message(&self) -> String {
        match self.level {
            DeprecationLevel::Warning => t_with_params(
                "deprecation.warningMessage",
                &[
                    ("model", self.model_name),
                    ("date", self.default_sunset_date()),
                    ("replacement", self.replacement),
                ],
            ),
            DeprecationLevel::Migrate => t_with_params(
                "deprecation.migrateMessage",
                &[
                    ("model", self.model_name),
                    ("date", self.default_sunset_date()),
                    ("replacement", self.replacement),
                ],
            ),
            DeprecationLevel::Sunset => t_with_params(
                "deprecation.sunsetMessage",
                &[
                    ("model", self.model_name),
                    ("date", self.default_sunset_date()),
                    ("replacement", self.replacement),
                ],
            ),
        }
    }
}

/// 废弃模型注册表。
///
/// 参考 TS utils/model/deprecation.ts DEPRECATED_MODELS。
pub const DEPRECATION_REGISTRY: &[DeprecationInfo] = &[
    // Claude 3 Opus
    DeprecationInfo {
        model_id: "claude-3-opus-20240229",
        model_name: "Claude 3 Opus",
        sunset_dates: &[
            ("firstParty", "2026-01-05"),
            ("bedrock", "2026-01-15"),
            ("vertex", "2026-01-05"),
        ],
        replacement: "claude-opus-4-6",
        level: DeprecationLevel::Migrate,
    },
    // Claude 3.5 Sonnet (v1)
    DeprecationInfo {
        model_id: "claude-3-5-sonnet-20240620",
        model_name: "Claude 3.5 Sonnet (v1)",
        sunset_dates: &[("firstParty", "2025-12-15")],
        replacement: "claude-sonnet-4-6",
        level: DeprecationLevel::Migrate,
    },
    // Claude 3.7 Sonnet
    DeprecationInfo {
        model_id: "claude-3-7-sonnet-20250219",
        model_name: "Claude 3.7 Sonnet",
        sunset_dates: &[
            ("firstParty", "2026-02-19"),
            ("bedrock", "2026-04-28"),
            ("vertex", "2026-05-11"),
        ],
        replacement: "claude-sonnet-4-6",
        level: DeprecationLevel::Warning,
    },
    // Claude 3.5 Haiku
    DeprecationInfo {
        model_id: "claude-3-5-haiku-20241022",
        model_name: "Claude 3.5 Haiku",
        sunset_dates: &[("firstParty", "2026-02-19")],
        replacement: "claude-haiku-4-5-20251001",
        level: DeprecationLevel::Warning,
    },
    // PoemAI 命名的旧版本（兼容别名）
    DeprecationInfo {
        model_id: "poem-3-5-sonnet-20240620",
        model_name: "Claude 3.5 Sonnet (v1)",
        sunset_dates: &[("firstParty", "2025-12-15")],
        replacement: "poem-sonnet-4-6",
        level: DeprecationLevel::Migrate,
    },
    DeprecationInfo {
        model_id: "poem-3-7-sonnet-20250219",
        model_name: "Claude 3.7 Sonnet",
        sunset_dates: &[
            ("firstParty", "2026-02-19"),
            ("bedrock", "2026-04-28"),
            ("vertex", "2026-05-11"),
        ],
        replacement: "poem-sonnet-4-6",
        level: DeprecationLevel::Warning,
    },
    DeprecationInfo {
        model_id: "poem-3-5-haiku-20241022",
        model_name: "Claude 3.5 Haiku",
        sunset_dates: &[("firstParty", "2026-02-19")],
        replacement: "poem-haiku-4-5-20251001",
        level: DeprecationLevel::Warning,
    },
];

/// 检查模型是否已废弃。
///
/// 返回 `Some(DeprecationInfo)` 如果模型在废弃表中，否则返回 `None`。
pub fn check_deprecation(model: &str) -> Option<&'static DeprecationInfo> {
    DEPRECATION_REGISTRY
        .iter()
        .find(|info| info.model_id == model)
}

/// 检查模型是否需要迁移（Migrate 或 Sunset 级别）。
pub fn needs_migration(model: &str) -> bool {
    check_deprecation(model)
        .map(|info| {
            matches!(
                info.level,
                DeprecationLevel::Migrate | DeprecationLevel::Sunset
            )
        })
        .unwrap_or(false)
}

/// 获取模型的替代模型 ID。
///
/// 如果模型未废弃，返回 `None`。
pub fn get_replacement(model: &str) -> Option<&'static str> {
    check_deprecation(model).map(|info| info.replacement)
}

/// 获取废弃警告消息。
///
/// 如果模型未废弃，返回 `None`。
pub fn get_deprecation_warning(model: &str) -> Option<String> {
    check_deprecation(model).map(|info| info.warning_message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_claude_3_opus_deprecated() {
        let info = check_deprecation("claude-3-opus-20240229");
        assert!(info.is_some());
        let info = info.unwrap();
        assert_eq!(info.model_name, "Claude 3 Opus");
        assert_eq!(info.replacement, "claude-opus-4-6");
        assert_eq!(info.level, DeprecationLevel::Migrate);
    }

    #[test]
    fn check_claude_3_7_sonnet_warning() {
        let info = check_deprecation("claude-3-7-sonnet-20250219");
        assert!(info.is_some());
        let info = info.unwrap();
        assert_eq!(info.level, DeprecationLevel::Warning);
    }

    #[test]
    fn check_new_model_not_deprecated() {
        let info = check_deprecation("claude-sonnet-4-6");
        assert!(info.is_none());
    }

    #[test]
    fn poem_naming_aliases_deprecated() {
        let info = check_deprecation("poem-3-7-sonnet-20250219");
        assert!(info.is_some());
        let info = info.unwrap();
        assert_eq!(info.replacement, "poem-sonnet-4-6");
    }

    #[test]
    fn needs_migration_for_migrate_level() {
        assert!(needs_migration("claude-3-opus-20240229"));
        assert!(needs_migration("claude-3-5-sonnet-20240620"));
        assert!(!needs_migration("claude-3-7-sonnet-20250219")); // Warning level
        assert!(!needs_migration("claude-sonnet-4-6"));
    }

    #[test]
    fn get_replacement_returns_correct_model() {
        assert_eq!(
            get_replacement("claude-3-opus-20240229"),
            Some("claude-opus-4-6")
        );
        assert_eq!(
            get_replacement("claude-3-5-haiku-20241022"),
            Some("claude-haiku-4-5-20251001")
        );
        assert_eq!(get_replacement("claude-sonnet-4-6"), None);
    }

    #[test]
    fn warning_message_format() {
        let msg = get_deprecation_warning("claude-3-opus-20240229");
        assert!(msg.is_some());
        let msg = msg.unwrap();
        assert!(msg.contains("Claude 3 Opus"));
        assert!(msg.contains("claude-opus-4-6"));
        assert!(msg.contains("2026-01-05"));
    }

    #[test]
    fn sunset_date_for_provider() {
        let info = check_deprecation("claude-3-7-sonnet-20250219").unwrap();
        assert_eq!(info.sunset_date_for("firstParty"), Some("2026-02-19"));
        assert_eq!(info.sunset_date_for("bedrock"), Some("2026-04-28"));
        assert_eq!(info.sunset_date_for("vertex"), Some("2026-05-11"));
        assert_eq!(info.sunset_date_for("unknown"), None);
    }

    #[test]
    fn deprecation_level_display() {
        assert!(!format!("{}", DeprecationLevel::Warning).is_empty());
        assert!(!format!("{}", DeprecationLevel::Migrate).is_empty());
        assert!(!format!("{}", DeprecationLevel::Sunset).is_empty());
    }
}
