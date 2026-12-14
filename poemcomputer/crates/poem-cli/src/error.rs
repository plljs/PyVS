//! 具有唯一错误代码的 CLI 错误类型。
//!
//! 每个错误都有唯一代码，便于识别。
//! 错误代码格式：[0xP000XXXX]
//!
//! poem-cli 错误代码范围：0xP0003001 - 0xP0003999

use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};

/// CLI 结构化错误 envelope。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliErrorEnvelope {
    pub code: String,
    pub key: String,
    pub params: Map<String, Value>,
    pub detail: String,
    #[serde(rename = "exitCode")]
    pub exit_code: i32,
    pub source: String,
}

impl Display for CliErrorEnvelope {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}",
            serde_json::to_string(self).map_err(|_| std::fmt::Error)?
        )
    }
}

/// CLI 错误，每个错误都有唯一的错误代码。
///
/// 错误代码分配：
/// - 0xP0003001-0xP0003010: 参数错误
/// - 0xP0003011-0xP0003020: 输入错误
/// - 0xP0003021-0xP0003030: 执行错误
/// - 0xP0003031-0xP0003040: 权限错误
/// - 0xP0003041-0xP0003050: 配置错误
/// - 0xP0003051-0xP0003060: 会话错误
/// - 0xP0003061-0xP0003070: 网络错误
/// - 0xP0003071-0xP0003080: 插件错误
/// - 0xP0003081-0xP0003090: 迁移错误
/// - 0xP0003091-0xP0003100: 认证错误
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    /// [0xP0003001] 参数非法。
    InvalidArgs {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003011] 输入非法。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003021] 操作取消。
    Cancelled,

    /// [0xP0003022] 操作超时。
    TimedOut,

    /// [0xP0003031] 权限拒绝。
    PermissionDenied,

    /// [0xP0003041] 配置错误。
    Config {
        /// 错误原因。
        reason: String,
    },

    /// [voice.*] 语音领域结构化错误。
    Voice {
        /// 语音稳定错误码。
        code: String,
        /// 语言系统 key。
        key: String,
        /// 翻译参数。
        params: Map<String, Value>,
        /// 原始诊断详情。
        detail: String,
    },

    /// [0xP0003052] 会话错误。
    SessionError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003053] 会话未找到。
    SessionNotFound {
        /// 会话 ID。
        session_id: String,
    },

    /// [0xP0003061] 网络请求错误。
    NetworkError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003062] API 调用错误。
    ApiError {
        /// API 名称。
        api_name: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003071] 插件加载错误。
    PluginLoadError {
        /// 插件名称。
        plugin_name: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003072] 插件执行错误。
    PluginExecutionError {
        /// 插件名称。
        plugin_name: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003091] 认证错误。
    AuthError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003092] 登录已过期。
    AuthExpired,

    /// [0xP0003093] 未登录。
    NotLoggedIn,

    /// [0xP0003101] 文件操作错误。
    FileError {
        /// 文件路径。
        path: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003102] 目录操作错误。
    DirectoryError {
        /// 目录路径。
        path: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003111] TUI 错误。
    TuiError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003112] 终端设置错误。
    TerminalError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003121] 内存操作错误。
    MemoryError {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0003122] 状态栏错误。
    StatusLineError {
        /// 错误原因。
        reason: String,
    },
}

impl Display for CliError {
    /// 将 CLI 错误转换为稳定文案（含错误代码）。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "[{}] {}",
            self.error_code(),
            self.localized_message(poem_i18n::get_language())
        )
    }
}

impl Error for CliError {}

impl From<poem_voice::VoiceError> for CliError {
    fn from(error: poem_voice::VoiceError) -> Self {
        let params = error
            .params()
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect();
        Self::Voice {
            code: error.code().to_string(),
            key: error.message_key().to_string(),
            params,
            detail: error.detail().to_string(),
        }
    }
}

impl CliError {
    /// 返回用于 UI 翻译的稳定 message key。
    pub fn message_key(&self) -> &str {
        match self {
            Self::InvalidArgs { .. } => "errors.cli.invalidArgs",
            Self::InvalidInput { .. } => "errors.cli.invalidInput",
            Self::Cancelled => "errors.cli.cancelled",
            Self::TimedOut => "errors.cli.timedOut",
            Self::PermissionDenied => "errors.cli.permissionDenied",
            Self::Config { .. } => "errors.cli.config",
            Self::Voice { key, .. } => key,
            Self::SessionError { .. } => "errors.cli.session",
            Self::SessionNotFound { .. } => "errors.cli.sessionNotFound",
            Self::NetworkError { .. } => "errors.cli.network",
            Self::ApiError { .. } => "errors.cli.api",
            Self::PluginLoadError { .. } => "errors.cli.pluginLoad",
            Self::PluginExecutionError { .. } => "errors.cli.pluginExecution",
            Self::AuthError { .. } => "errors.cli.auth",
            Self::AuthExpired => "errors.cli.authExpired",
            Self::NotLoggedIn => "errors.cli.notLoggedIn",
            Self::FileError { .. } => "errors.cli.file",
            Self::DirectoryError { .. } => "errors.cli.directory",
            Self::TuiError { .. } => "errors.cli.tui",
            Self::TerminalError { .. } => "errors.cli.terminal",
            Self::MemoryError { .. } => "errors.cli.memory",
            Self::StatusLineError { .. } => "errors.cli.statusLine",
        }
    }

    /// 返回结构化翻译参数。
    pub fn params(&self) -> Map<String, Value> {
        let mut params = Map::new();
        match self {
            Self::Voice {
                params: voice_params,
                ..
            } => {
                params.extend(voice_params.clone());
            }
            Self::Config { reason } => {
                params.insert("reason".to_string(), Value::String(reason.clone()));
            }
            Self::InvalidArgs { reason }
            | Self::InvalidInput { reason }
            | Self::SessionError { reason }
            | Self::NetworkError { reason }
            | Self::AuthError { reason }
            | Self::TuiError { reason }
            | Self::TerminalError { reason }
            | Self::MemoryError { reason }
            | Self::StatusLineError { reason } => {
                params.insert("reason".to_string(), Value::String(reason.clone()));
            }
            Self::SessionNotFound { session_id } => {
                params.insert("sessionId".to_string(), Value::String(session_id.clone()));
            }
            Self::ApiError { api_name, reason } => {
                params.insert("api".to_string(), Value::String(api_name.clone()));
                params.insert("reason".to_string(), Value::String(reason.clone()));
            }
            Self::PluginLoadError {
                plugin_name,
                reason,
            }
            | Self::PluginExecutionError {
                plugin_name,
                reason,
            } => {
                params.insert("plugin".to_string(), Value::String(plugin_name.clone()));
                params.insert("reason".to_string(), Value::String(reason.clone()));
            }
            Self::FileError { path, reason } | Self::DirectoryError { path, reason } => {
                params.insert("path".to_string(), Value::String(path.clone()));
                params.insert("reason".to_string(), Value::String(reason.clone()));
            }
            Self::Cancelled
            | Self::TimedOut
            | Self::PermissionDenied
            | Self::AuthExpired
            | Self::NotLoggedIn => {}
        }
        params
    }

    /// 返回稳定的结构化错误 envelope。
    pub fn envelope(&self) -> CliErrorEnvelope {
        CliErrorEnvelope {
            code: self.error_code().to_string(),
            key: self.message_key().to_string(),
            params: self.params(),
            detail: self.to_string(),
            exit_code: self.exit_code(),
            source: "cli".to_string(),
        }
    }

    /// 返回进程退出码；内部错误码与进程退出码保持独立。
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::InvalidArgs { .. } => 2,
            Self::Cancelled => 130,
            Self::PermissionDenied => 77,
            _ => 1,
        }
    }

    /// 使用统一 catalog 按 locale 渲染错误标题和动态参数。
    pub fn localized_message(&self, locale: poem_i18n::Locale) -> String {
        let catalog = poem_i18n::I18nCatalog::builtin();
        let mut params = Vec::new();
        match self {
            Self::Voice {
                params: voice_params,
                ..
            } => {
                params.extend(
                    voice_params.iter().filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.as_str(), value))
                    }),
                );
            }
            Self::InvalidArgs { reason }
            | Self::InvalidInput { reason }
            | Self::Config { reason }
            | Self::SessionError { reason }
            | Self::NetworkError { reason }
            | Self::AuthError { reason }
            | Self::TuiError { reason }
            | Self::TerminalError { reason }
            | Self::MemoryError { reason }
            | Self::StatusLineError { reason } => params.push(("reason", reason.as_str())),
            Self::SessionNotFound { session_id } => params.push(("sessionId", session_id.as_str())),
            Self::ApiError { api_name, reason } => {
                params.push(("api", api_name.as_str()));
                params.push(("reason", reason.as_str()));
            }
            Self::PluginLoadError {
                plugin_name,
                reason,
            }
            | Self::PluginExecutionError {
                plugin_name,
                reason,
            } => {
                params.push(("plugin", plugin_name.as_str()));
                params.push(("reason", reason.as_str()));
            }
            Self::FileError { path, reason } | Self::DirectoryError { path, reason } => {
                params.push(("path", path.as_str()));
                params.push(("reason", reason.as_str()));
            }
            Self::Cancelled
            | Self::TimedOut
            | Self::PermissionDenied
            | Self::AuthExpired
            | Self::NotLoggedIn => {}
        }
        catalog.t_with_params(locale, self.message_key(), &params)
    }

    /// 将结构化错误按 locale 渲染为用户文案。
    pub fn localized_message_with_params(
        &self,
        locale: poem_i18n::Locale,
        message_key: &str,
        params: BTreeMap<String, String>,
    ) -> String {
        let catalog = poem_i18n::I18nCatalog::builtin();
        let borrowed = params
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        catalog.t_with_params(locale, message_key, &borrowed)
    }

    pub fn error_code(&self) -> &str {
        match self {
            CliError::Voice { code, .. } => code,
            CliError::InvalidArgs { .. } => "0xP0003001",
            CliError::InvalidInput { .. } => "0xP0003011",
            CliError::Cancelled => "0xP0003021",
            CliError::TimedOut => "0xP0003022",
            CliError::PermissionDenied => "0xP0003031",
            CliError::Config { .. } => "0xP0003041",
            CliError::SessionError { .. } => "0xP0003052",
            CliError::SessionNotFound { .. } => "0xP0003053",
            CliError::NetworkError { .. } => "0xP0003061",
            CliError::ApiError { .. } => "0xP0003062",
            CliError::PluginLoadError { .. } => "0xP0003071",
            CliError::PluginExecutionError { .. } => "0xP0003072",
            CliError::AuthError { .. } => "0xP0003091",
            CliError::AuthExpired => "0xP0003092",
            CliError::NotLoggedIn => "0xP0003093",
            CliError::FileError { .. } => "0xP0003101",
            CliError::DirectoryError { .. } => "0xP0003102",
            CliError::TuiError { .. } => "0xP0003111",
            CliError::TerminalError { .. } => "0xP0003112",
            CliError::MemoryError { .. } => "0xP0003121",
            CliError::StatusLineError { .. } => "0xP0003122",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CliError;

    #[test]
    fn display_uses_canonical_catalog_and_preserves_dynamic_reason() {
        let rendered = CliError::Config {
            reason: "compact: no conversation messages".to_string(),
        }
        .to_string();

        assert!(rendered.starts_with("[0xP0003041]"), "{rendered}");
        assert!(
            rendered.contains("compact: no conversation messages"),
            "{rendered}"
        );
        assert!(!rendered.contains("errors.cli.config"), "{rendered}");
        assert!(!rendered.contains("{reason}"), "{rendered}");
    }
}
