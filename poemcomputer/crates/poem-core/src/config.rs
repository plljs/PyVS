//! PoemAI 配置管理模块。
//!
//! 提供核心配置快照和权限模式定义，用于第一阶段 mock core 的配置注入。
//!
//! 文件名称：config.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::backend::CoreError;
use poem_i18n::t_with_params;
use std::path::PathBuf;

/// 权限模式枚举。
///
/// 第一阶段只表达 mock core 是否允许处理请求，不覆盖真实工具权限细节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionMode {
    /// 默认询问模式；mock core 中等价于允许普通查询，但后续工具必须走权限弹窗。
    Ask,
    /// 允许只读能力；mock core 查询属于只读能力。
    AllowReadonly,
    /// 拒绝所有能力。
    DenyAll,
}

/// Rust core 配置快照结构体。
///
/// 该结构是第一阶段依赖注入入口；它不直接读取环境变量或配置文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreConfigSnapshot {
    /// 新项目名称。
    pub project_name: String,
    /// 当前工作目录，仅作为结构化输入保存。
    pub cwd: PathBuf,
    /// mock core 允许输出的最大事件数量。
    pub max_events: usize,
    /// 第一阶段权限模式。
    pub permission_mode: PermissionMode,
}

impl CoreConfigSnapshot {
    /// 构造配置快照。
    ///
    /// # 参数
    /// - `project_name`: 新项目名称
    /// - `cwd`: 调用方传入的当前目录
    /// - `max_events`: 允许 mock core 返回的事件上限
    /// - `permission_mode`: 权限模式
    ///
    /// # 返回值
    /// 成功返回Ok(CoreConfigSnapshot)，项目名为空或事件上限为零时返回Err(CoreError::InvalidRequest)
    ///
    /// # 功能说明
    /// 返回值只保存结构化配置，不读取环境变量、不访问磁盘。
    pub fn new(
        project_name: impl Into<String>,
        cwd: impl Into<PathBuf>,
        max_events: usize,
        permission_mode: PermissionMode,
    ) -> Result<Self, CoreError> {
        let project_name = project_name.into();

        // 检查项目名称是否为空
        if project_name.trim().is_empty() {
            return Err(CoreError::InvalidRequest {
                reason: t_with_params("config.projectNameCannotBeEmpty", &[]),
            });
        }

        // 检查事件上限是否有效
        if max_events == 0 {
            return Err(CoreError::InvalidRequest {
                reason: t_with_params("config.maxEventsMustBePositive", &[]),
            });
        }

        Ok(Self {
            project_name,
            cwd: cwd.into(),
            max_events,
            permission_mode,
        })
    }

    /// 构造 PoemAI 默认 mock 配置。
    ///
    /// # 参数
    /// - `cwd`: 调用方传入的当前目录
    ///
    /// # 返回值
    /// 返回PoemAI默认mock配置实例
    ///
    /// # 功能说明
    /// 该函数不读取真实配置文件，也不修改任何全局状态。
    /// 当内置默认值不合法时返回 `CoreError`。
    pub fn poemai_mock(cwd: impl Into<PathBuf>) -> Result<Self, CoreError> {
        Self::new("PoemAI", cwd, 16, PermissionMode::Ask)
    }

    /// 构造不会失败的 PoemAI mock 配置。
    ///
    /// # 参数
    /// - `cwd`: 调用方传入的当前目录
    ///
    /// # 返回值
    /// 返回使用固定合法默认值的配置对象
    ///
    /// # 功能说明
    /// 该函数不读取真实配置文件，也不修改任何全局状态。
    /// 该函数用于 `MockCoreBackend::new` 这类不能返回 `Result` 的构造路径。
    pub fn poemai_mock_defaults(cwd: impl Into<PathBuf>) -> Self {
        Self {
            project_name: "PoemAI".to_string(),
            cwd: cwd.into(),
            max_events: 16,
            permission_mode: PermissionMode::Ask,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CoreConfigSnapshot, PermissionMode};

    /// 校验默认配置可以构造。
    ///
    /// 输入是测试目录；返回值必须包含 PoemAI 项目名和非零事件上限。
    /// 测试不读取磁盘，也不依赖旧项目。
    #[test]
    fn default_config_is_valid() {
        let config = CoreConfigSnapshot::poemai_mock(".").unwrap();
        assert_eq!(config.project_name, "PoemAI");
        assert!(config.max_events > 0);
    }

    /// 校验非法配置会被拒绝。
    ///
    /// 输入为空项目名和零事件上限；返回值必须是错误。
    /// 测试无外部副作用。
    #[test]
    fn invalid_config_is_rejected() {
        assert!(CoreConfigSnapshot::new("", ".", 1, PermissionMode::Ask).is_err());
        assert!(CoreConfigSnapshot::new("PoemAI", ".", 0, PermissionMode::Ask).is_err());
    }
}
