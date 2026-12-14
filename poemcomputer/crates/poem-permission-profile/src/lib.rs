//! PoemAI Permission Profile System.
//!
//! 此 crate 提供用于配置沙箱策略的权限配置。
//! 提供三个预定义配置：只读、工作区和完全危险访问。

pub mod error;
pub mod profile;

use std::path::PathBuf;
use thiserror::Error;

/// 权限配置操作的错误类型。
#[derive(Debug, Error)]
pub enum ProfileError {
    /// 无效配置。
    #[error("[0xP0017001] Invalid configuration: {0}")]
    InvalidConfig(String),

    /// 路径不存在。
    #[error("[0xP0017002] Path not found: {0}")]
    PathNotFound(String),

    /// 网络访问被拒绝。
    #[error("[0xP0017003] Network access denied: {0}")]
    NetworkDenied(String),

    /// 文件操作被拒绝。
    #[error("[0xP0017004] File operation denied: {0}")]
    FileDenied(String),

    /// 其他错误。
    #[error("[0xP0017005] {0}")]
    Other(String),
}

impl ProfileError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-permission-profile 子范围 0xP0017001–0xP0017005。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "0xP0017001",
            Self::PathNotFound(_) => "0xP0017002",
            Self::NetworkDenied(_) => "0xP0017003",
            Self::FileDenied(_) => "0xP0017004",
            Self::Other(_) => "0xP0017005",
        }
    }
}

/// 权限配置类型。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PermissionProfile {
    /// 只读模式：不允许写操作。
    ReadOnly {
        /// 可读目录列表。
        readable_roots: Vec<PathBuf>,
    },
    /// 工作区模式：允许在工作区目录内写入。
    Workspace {
        /// 可写目录列表。
        writable_roots: Vec<PathBuf>,
        /// 是否允许网络访问。
        network_access: bool,
    },
    /// 完全访问模式：无限制（危险）。
    DangerFullAccess,
}

impl PermissionProfile {
    /// 创建新的只读配置。
    pub fn read_only(readable_roots: Vec<PathBuf>) -> Self {
        Self::ReadOnly { readable_roots }
    }

    /// 创建允许网络访问的新工作区配置。
    pub fn workspace(writable_roots: Vec<PathBuf>) -> Self {
        Self::workspace_with_network(writable_roots, true)
    }

    /// 创建具有指定网络访问权限的新工作区配置。
    pub fn workspace_with_network(writable_roots: Vec<PathBuf>, network_access: bool) -> Self {
        Self::Workspace {
            writable_roots,
            network_access,
        }
    }

    /// 获取受信任项目的默认配置。
    pub fn default_for_trusted_project() -> Self {
        Self::Workspace {
            writable_roots: vec![std::env::current_dir().unwrap_or_default()],
            network_access: true,
        }
    }

    /// 获取不受信任项目的默认配置。
    pub fn default_for_untrusted_project() -> Self {
        Self::read_only(vec![])
    }

    /// 根据此配置检查路径是否可读。
    pub fn can_read(&self, path: &PathBuf) -> bool {
        match self {
            Self::ReadOnly { readable_roots } => {
                readable_roots.iter().any(|root| path.starts_with(root))
            }
            Self::Workspace { writable_roots, .. } => {
                writable_roots.iter().any(|root| path.starts_with(root))
            }
            Self::DangerFullAccess => true,
        }
    }

    /// 根据此配置检查路径是否可写。
    pub fn can_write(&self, path: &PathBuf) -> bool {
        match self {
            Self::ReadOnly { .. } => false,
            Self::Workspace { writable_roots, .. } => {
                writable_roots.iter().any(|root| path.starts_with(root))
            }
            Self::DangerFullAccess => true,
        }
    }

    /// 检查是否允许网络访问。
    pub fn can_network(&self) -> bool {
        matches!(
            self,
            Self::Workspace {
                network_access: true,
                ..
            } | Self::DangerFullAccess
        )
    }

    /// 获取可读路径列表。
    pub fn readable_paths(&self) -> Option<&Vec<PathBuf>> {
        match self {
            Self::ReadOnly { readable_roots, .. } => Some(readable_roots),
            _ => None,
        }
    }

    /// 获取可写路径列表。
    pub fn writable_paths(&self) -> Option<&Vec<PathBuf>> {
        match self {
            Self::Workspace { writable_roots, .. } => Some(writable_roots),
            _ => None,
        }
    }

    /// 获取网络访问设置。
    pub fn network_access(&self) -> Option<bool> {
        match self {
            Self::Workspace { network_access, .. } => Some(*network_access),
            _ => None,
        }
    }

    /// 将此配置转换为沙箱策略字符串表示。
    pub fn to_sandbox_policy(&self) -> SandboxPolicy {
        match self {
            Self::ReadOnly { readable_roots } => SandboxPolicy::ReadOnly {
                roots: readable_roots.clone(),
            },
            Self::Workspace {
                writable_roots,
                network_access,
            } => SandboxPolicy::Workspace {
                roots: writable_roots.clone(),
                network_allowed: *network_access,
            },
            Self::DangerFullAccess => SandboxPolicy::Unrestricted,
        }
    }

    /// 从 JSON 值解析配置。
    pub fn from_json(value: &serde_json::Value) -> Result<Self, ProfileError> {
        let profile_type = value
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ProfileError::InvalidConfig("Missing 'type' field".to_string()))?;

        match profile_type {
            "read_only" => {
                let roots = value
                    .get("readable_roots")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(PathBuf::from))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Self::ReadOnly {
                    readable_roots: roots,
                })
            }
            "workspace" => {
                let roots = value
                    .get("writable_roots")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(PathBuf::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let network_access = value
                    .get("network_access")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                Ok(Self::Workspace {
                    writable_roots: roots,
                    network_access,
                })
            }
            "danger_full_access" => Ok(Self::DangerFullAccess),
            _ => Err(ProfileError::InvalidConfig(format!(
                "Unknown profile type: {}",
                profile_type
            ))),
        }
    }

    /// 将此配置序列化为 JSON。
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::ReadOnly { readable_roots } => serde_json::json!({
                "type": "read_only",
                "readable_roots": readable_roots.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>()
            }),
            Self::Workspace {
                writable_roots,
                network_access,
            } => serde_json::json!({
                "type": "workspace",
                "writable_roots": writable_roots.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
                "network_access": *network_access
            }),
            Self::DangerFullAccess => serde_json::json!({
                "type": "danger_full_access"
            }),
        }
    }
}

/// 从权限配置派生的沙箱策略。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum SandboxPolicy {
    /// 具有特定根目录的只读沙箱。
    ReadOnly {
        /// 可读目录列表。
        roots: Vec<PathBuf>,
    },
    /// 具有特定根目录的工作区沙箱。
    Workspace {
        /// 可写目录列表。
        roots: Vec<PathBuf>,
        /// 是否允许网络访问。
        network_allowed: bool,
    },
    /// 无限制沙箱。
    Unrestricted,
}

impl SandboxPolicy {
    /// 创建只读策略。
    pub fn read_only(roots: Vec<PathBuf>) -> Self {
        Self::ReadOnly { roots }
    }

    /// 创建工作区策略。
    pub fn workspace(roots: Vec<PathBuf>, network_allowed: bool) -> Self {
        Self::Workspace {
            roots,
            network_allowed,
        }
    }

    /// 检查路径是否可读。
    pub fn can_read(&self, path: &PathBuf) -> bool {
        match self {
            Self::ReadOnly { roots } => roots.iter().any(|r| path.starts_with(r)),
            Self::Workspace { roots, .. } => roots.iter().any(|r| path.starts_with(r)),
            Self::Unrestricted => true,
        }
    }

    /// 检查路径是否可写。
    pub fn can_write(&self, path: &PathBuf) -> bool {
        match self {
            Self::ReadOnly { .. } => false,
            Self::Workspace { roots, .. } => roots.iter().any(|r| path.starts_with(r)),
            Self::Unrestricted => true,
        }
    }

    /// 检查是否允许网络访问。
    pub fn network_allowed(&self) -> bool {
        matches!(self, Self::Workspace { network_allowed, .. } if *network_allowed) || {
            matches!(self, Self::Unrestricted)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_only_profile() {
        let profile = PermissionProfile::read_only(vec![PathBuf::from("/read")]);
        assert!(profile.can_read(&PathBuf::from("/read/file")));
        assert!(!profile.can_write(&PathBuf::from("/read/file")));
        assert!(!profile.can_network());
    }

    #[test]
    fn test_workspace_profile() {
        let profile = PermissionProfile::workspace(vec![PathBuf::from("/work")]);
        assert!(profile.can_write(&PathBuf::from("/work/file")));
        assert!(profile.can_network());
    }

    #[test]
    fn test_danger_full_access() {
        let profile = PermissionProfile::DangerFullAccess;
        assert!(profile.can_read(&PathBuf::from("/anything")));
        assert!(profile.can_write(&PathBuf::from("/anything")));
        assert!(profile.can_network());
    }

    #[test]
    fn test_from_json() {
        let json = serde_json::json!({
            "type": "workspace",
            "writable_roots": ["/work"],
            "network_access": true
        });
        let profile: PermissionProfile = PermissionProfile::from_json(&json).unwrap();
        assert!(matches!(profile, PermissionProfile::Workspace { .. }));
    }

    #[test]
    fn test_to_json() {
        let profile = PermissionProfile::read_only(vec![PathBuf::from("/read")]);
        let json = profile.to_json();
        assert_eq!(json["type"], "read_only");
    }
}
