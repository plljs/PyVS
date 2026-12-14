//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 带唯一错误码的权限错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-permission 错误码范围：0xP0004001 - 0xP0004999

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误码的权限错误。
///
/// 错误码：
/// - 0xP0004001: OutsideAllowedRoots
/// - 0xP0004002: InvalidRule
/// - 0xP0004003: EmptyRoots
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionError {
    /// [0xP0004001] 路径在允许根目录之外。
    OutsideAllowedRoots {
        /// 路径文本。
        path: String,
    },

    /// [0xP0004002] 无效的权限规则。
    InvalidRule {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0004003] 空根目录。
    EmptyRoots,
}

impl Display for PermissionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            PermissionError::OutsideAllowedRoots { path } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("permission.error.outsideRoots", &[("path", path)])
                )
            }
            PermissionError::InvalidRule { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("permission.error.invalidRule", &[("reason", reason)])
                )
            }
            PermissionError::EmptyRoots => {
                write!(formatter, "{}", t("permission.error.emptyRoots"))
            }
        }
    }
}

impl Error for PermissionError {}

impl PermissionError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            PermissionError::OutsideAllowedRoots { .. } => "0xP0004001",
            PermissionError::InvalidRule { .. } => "0xP0004002",
            PermissionError::EmptyRoots => "0xP0004003",
        }
    }
}
