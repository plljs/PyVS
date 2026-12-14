use crate::RemoteError;
use poem_i18n::t_with_params;

/// 远程权限模式。
///
/// 模式表达 allow、deny、ask 三态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePermissionMode {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 询问。
    Ask,
}

/// 远程权限。
///
/// 权限对象控制 bridge 和 teleport 是否允许。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemotePermission {
    /// 权限模式。
    pub mode: RemotePermissionMode,
}

impl RemotePermission {
    /// 要求远程权限允许。
    ///
    /// 返回值表示是否可立即执行。
    pub fn require_allowed(self) -> Result<(), RemoteError> {
        match self.mode {
            RemotePermissionMode::Allow => Ok(()),
            RemotePermissionMode::Deny => Err(RemoteError::PermissionDenied),
            RemotePermissionMode::Ask => Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.remoteOperationRequiresUserConfirmation", &[]),
            }),
        }
    }
}
