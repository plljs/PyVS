//! 技能系统的错误类型。
//!
//! 每个错误都有唯一的错误代码，便于识别。
//! 错误代码格式：[0xP000XXXX]
//!
//! poem-skills 错误代码范围：0xP0001001 - 0xP0001999

use poem_i18n::t_with_params;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::path::PathBuf;

/// 技能错误，每个错误都有唯一的错误代码。
///
/// 错误代码分配：
/// - 0xP0001001-0xP0001010: 输入和权限错误
/// - 0xP0001011-0xP0001020: 执行和超时错误
/// - 0xP0001021-0xP0001030: IO 错误
/// - 0xP0001031-0xP0001040: 远程加载错误
/// - 0xP0001041-0xP0001050: 依赖错误
/// - 0xP0001051-0xP0001060: 解析错误
/// - 0xP0001061-0xP0001070: 注册表错误
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillError {
    /// [0xP0001001] 技能输入非法
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001002] 技能权限拒绝
    PermissionDenied,

    /// [0xP0001003] 技能操作已取消
    Cancelled,

    /// [0xP0001004] 技能操作已超时
    TimedOut,

    /// [0xP0001011] IO 错误
    IoError {
        /// 相关路径。
        path: PathBuf,
        /// 错误描述。
        source: String,
    },

    /// [0xP0001021] 远程加载错误
    RemoteError {
        /// URL。
        url: String,
        /// 错误描述。
        source: String,
    },

    /// [0xP0001031] 依赖错误
    DependencyError {
        /// 依赖名称。
        dependency: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001041] 技能解析错误
    ParseError {
        /// 解析失败的位置。
        location: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001051] 技能注册表错误
    RegistryError {
        /// 技能名称。
        skill_name: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001052] 技能未找到
    NotFound {
        /// 技能名称。
        skill_name: String,
    },

    /// [0xP0001053] 技能已存在
    AlreadyExists {
        /// 技能名称。
        skill_name: String,
    },

    /// [0xP0001061] 触发器匹配错误
    TriggerError {
        /// 触发器。
        trigger: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001062] 注入错误
    InjectionError {
        /// 技能名称。
        skill_name: String,
        /// 错误原因。
        reason: String,
    },

    /// [0xP0001063] 参数替换错误
    ArgumentSubstitutionError {
        /// 参数名称。
        argument: String,
        /// 错误原因。
        reason: String,
    },
}

impl Display for SkillError {
    /// 将技能错误转换为稳定文案（含错误代码）。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            SkillError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("skills.invalidInput", &[("reason", reason)])
                )
            }
            SkillError::PermissionDenied => {
                formatter.write_str("[0xP0001002] Skill permission denied")
            }
            SkillError::Cancelled => formatter.write_str("[0xP0001003] Skill operation cancelled"),
            SkillError::TimedOut => formatter.write_str("[0xP0001004] Skill operation timed out"),
            SkillError::IoError { path, source } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.ioError",
                        &[
                            ("path", &format!("{:?}", path)),
                            ("source", &format!("{:?}", source))
                        ]
                    )
                )
            }
            SkillError::RemoteError { url, source } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.remoteLoadError",
                        &[("url", &url.to_string()), ("source", &source.to_string())]
                    )
                )
            }
            SkillError::DependencyError { dependency, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.dependencyError",
                        &[
                            ("dependency", &dependency.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
            SkillError::ParseError { location, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.parseError",
                        &[
                            ("location", &location.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
            SkillError::RegistryError { skill_name, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.registryError",
                        &[
                            ("skill", &skill_name.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
            SkillError::NotFound { skill_name } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("skills.notFound", &[("skill", &skill_name.to_string())])
                )
            }
            SkillError::AlreadyExists { skill_name } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.alreadyExists",
                        &[("skill", &skill_name.to_string())]
                    )
                )
            }
            SkillError::TriggerError { trigger, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.triggerError",
                        &[
                            ("trigger", &trigger.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
            SkillError::InjectionError { skill_name, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.injectionError",
                        &[
                            ("skill", &skill_name.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
            SkillError::ArgumentSubstitutionError { argument, reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "skills.argumentSubstitutionError",
                        &[
                            ("argument", &argument.to_string()),
                            ("reason", &reason.to_string())
                        ]
                    )
                )
            }
        }
    }
}

impl Error for SkillError {}

impl From<std::io::Error> for SkillError {
    fn from(e: std::io::Error) -> Self {
        SkillError::IoError {
            path: PathBuf::new(),
            source: e.to_string(),
        }
    }
}

impl SkillError {
    /// 获取错误代码。
    pub fn error_code(&self) -> &'static str {
        match self {
            SkillError::InvalidInput { .. } => "0xP0001001",
            SkillError::PermissionDenied => "0xP0001002",
            SkillError::Cancelled => "0xP0001003",
            SkillError::TimedOut => "0xP0001004",
            SkillError::IoError { .. } => "0xP0001011",
            SkillError::RemoteError { .. } => "0xP0001021",
            SkillError::DependencyError { .. } => "0xP0001031",
            SkillError::ParseError { .. } => "0xP0001041",
            SkillError::RegistryError { .. } => "0xP0001051",
            SkillError::NotFound { .. } => "0xP0001052",
            SkillError::AlreadyExists { .. } => "0xP0001053",
            SkillError::TriggerError { .. } => "0xP0001061",
            SkillError::InjectionError { .. } => "0xP0001062",
            SkillError::ArgumentSubstitutionError { .. } => "0xP0001063",
        }
    }
}
