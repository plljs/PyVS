//! 具有唯一错误代码的插件错误类型。
//!
//! 错误代码格式：[0xP000XXXX]
//! poem-plugins 的错误代码：0xP000A001 - 0xP000A999

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误代码的插件错误。
///
/// 错误代码：
/// - 0xP000A001: InvalidInput
/// - 0xP000A002: PermissionDenied
/// - 0xP000A003: Cancelled
/// - 0xP000A004: TimedOut
/// - 0xP000A005: LoadFailed
/// - 0xP000A006: ExecutionFailed
/// - 0xP000A007: NotFound
/// - 0xP000A008: WasmModuleLoadFailed
/// - 0xP000A009: WasmInstantiationFailed
/// - 0xP000A010: WasmExecutionError
/// - 0xP000A011: WasmMemoryError
/// - 0xP000A012: WasmContextFailed
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PluginError {
    /// [0xP000A001] 输入无效。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000A002] 权限被拒绝。
    PermissionDenied,

    /// [0xP000A003] 操作已取消。
    Cancelled,

    /// [0xP000A004] 操作超时。
    TimedOut,

    /// [0xP000A005] 插件加载失败。
    LoadFailed {
        /// Error reason.
        reason: String,
    },

    /// [0xP000A006] 插件执行失败。
    ExecutionFailed {
        /// Error reason.
        reason: String,
    },

    /// [0xP000A007] 未找到插件。
    NotFound {
        /// Plugin ID.
        plugin_id: String,
    },

    /// [0xP000A008] WASM 模块加载失败。
    WasmModuleLoadFailed {
        /// Error reason.
        reason: String,
    },

    /// [0xP000A009] WASM 实例化失败。
    WasmInstantiationFailed {
        /// Error reason.
        reason: String,
    },

    /// [0xP000A010] WASM 执行错误。
    WasmExecutionError {
        /// Tool name.
        tool: String,
        /// Error reason.
        reason: String,
    },

    /// [0xP000A011] WASM 内存错误。
    WasmMemoryError {
        /// Error reason.
        reason: String,
    },

    /// [0xP000A012] WASM 上下文构建失败。
    WasmContextFailed {
        /// Error reason.
        reason: String,
    },
}

impl Display for PluginError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.invalidInput", &[("reason", reason)])
                )
            }
            PluginError::PermissionDenied => {
                write!(formatter, "{}", t("plugins.error.permissionDenied"))
            }
            PluginError::Cancelled => write!(formatter, "{}", t("plugins.error.cancelled")),
            PluginError::TimedOut => write!(formatter, "{}", t("plugins.error.timedOut")),
            PluginError::LoadFailed { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.loadFailed", &[("reason", reason)])
                )
            }
            PluginError::ExecutionFailed { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.executionFailed", &[("reason", reason)])
                )
            }
            PluginError::NotFound { plugin_id } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.notFound", &[("pluginId", plugin_id)])
                )
            }
            PluginError::WasmModuleLoadFailed { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.wasmModuleLoadFailed", &[("reason", reason)])
                )
            }
            PluginError::WasmInstantiationFailed { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "plugins.error.wasmInstantiationFailed",
                        &[("reason", reason)]
                    )
                )
            }
            PluginError::WasmExecutionError { tool, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "plugins.error.wasmExecutionError",
                        &[("tool", tool), ("reason", reason)]
                    )
                )
            }
            PluginError::WasmMemoryError { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.wasmMemoryError", &[("reason", reason)])
                )
            }
            PluginError::WasmContextFailed { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("plugins.error.wasmContextFailed", &[("reason", reason)])
                )
            }
        }
    }
}

impl Error for PluginError {}

impl PluginError {
    /// 获取错误代码。
    pub fn error_code(&self) -> &'static str {
        match self {
            PluginError::InvalidInput { .. } => "0xP000A001",
            PluginError::PermissionDenied => "0xP000A002",
            PluginError::Cancelled => "0xP000A003",
            PluginError::TimedOut => "0xP000A004",
            PluginError::LoadFailed { .. } => "0xP000A005",
            PluginError::ExecutionFailed { .. } => "0xP000A006",
            PluginError::NotFound { .. } => "0xP000A007",
            PluginError::WasmModuleLoadFailed { .. } => "0xP000A008",
            PluginError::WasmInstantiationFailed { .. } => "0xP000A009",
            PluginError::WasmExecutionError { .. } => "0xP000A010",
            PluginError::WasmMemoryError { .. } => "0xP000A011",
            PluginError::WasmContextFailed { .. } => "0xP000A012",
        }
    }
}
