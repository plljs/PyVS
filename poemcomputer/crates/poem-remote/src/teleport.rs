use crate::{
    RemoteError, RemotePermission, RemotePermissionMode, RemotePlatform, normalize_remote_target,
};
use poem_i18n::t_with_params;

/// Teleport 会话。
///
/// 会话描述远程目标和是否已连接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportSession {
    /// 远程目标。
    pub target: String,
    /// 是否已连接。
    pub connected: bool,
    /// 远程平台。
    pub platform: RemotePlatform,
    /// 远程权限模式。
    pub permission_mode: RemotePermissionMode,
}

impl TeleportSession {
    /// 创建 teleport 会话。
    ///
    /// `target` 是远程目标；`permission` 是远程权限。
    pub fn connect(
        target: impl Into<String>,
        permission: RemotePermission,
    ) -> Result<Self, RemoteError> {
        Self::connect_for_platform(target, RemotePlatform::Linux, permission)
    }

    /// 为指定平台创建 teleport 会话。
    ///
    /// `target` 是远程目标；`platform` 是目标平台；`permission` 是远程权限。
    pub fn connect_for_platform(
        target: impl Into<String>,
        platform: RemotePlatform,
        permission: RemotePermission,
    ) -> Result<Self, RemoteError> {
        permission.require_allowed()?;
        let target = target.into();
        if target.trim().is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.teleportTargetCannotBeEmpty", &[]),
            });
        }
        Ok(Self {
            target: normalize_remote_target(&target, platform),
            connected: true,
            platform,
            permission_mode: permission.mode,
        })
    }

    /// 断开 teleport 会话。
    ///
    /// 返回值表示会话已经进入未连接状态。
    pub fn disconnect(&mut self) {
        self.connected = false;
    }

    /// 生成可展示快照。
    ///
    /// 返回值不包含 secret，只保留目标、平台和连接状态。
    pub fn snapshot(&self) -> TeleportSnapshot {
        TeleportSnapshot {
            target: self.target.clone(),
            connected: self.connected,
            platform: self.platform,
            permission_mode: self.permission_mode,
        }
    }

    /// 生成可恢复的会话接管快照。
    ///
    /// `session_id` 是远程会话 ID；`last_sequence_num` 是 SSE/事件流高水位线。快照只保存
    /// 恢复连接所需的非 secret 元数据，不包含 token、secret 或用户消息内容。
    pub fn handoff_snapshot(
        &self,
        session_id: impl Into<String>,
        last_sequence_num: u64,
    ) -> Result<TeleportHandoffSnapshot, RemoteError> {
        let snapshot = TeleportHandoffSnapshot {
            session_id: session_id.into(),
            target: self.target.clone(),
            platform: self.platform,
            permission_mode: self.permission_mode,
            connected: self.connected,
            last_sequence_num,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// 从会话接管快照恢复 Teleport 会话。
    ///
    /// 恢复只重建本地状态，不访问网络；调用方必须随后用 `last_sequence_num` 接续远程事件流。
    pub fn restore_from_handoff(snapshot: &TeleportHandoffSnapshot) -> Result<Self, RemoteError> {
        snapshot.validate()?;
        Ok(Self {
            target: normalize_remote_target(&snapshot.target, snapshot.platform),
            connected: snapshot.connected,
            platform: snapshot.platform,
            permission_mode: snapshot.permission_mode,
        })
    }
}

/// Teleport 快照。
///
/// 快照用于 UI 和 golden 对照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportSnapshot {
    /// 远程目标。
    pub target: String,
    /// 是否连接。
    pub connected: bool,
    /// 远程平台。
    pub platform: RemotePlatform,
    /// 远程权限模式。
    pub permission_mode: RemotePermissionMode,
}

/// Teleport 会话接管快照。
///
/// 快照用于 CLI 重启、传输断线或会话接管后的恢复审计。它刻意不保存任何 secret。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportHandoffSnapshot {
    /// 会话 ID。
    pub session_id: String,
    /// 远程目标。
    pub target: String,
    /// 远程平台。
    pub platform: RemotePlatform,
    /// 权限模式。
    pub permission_mode: RemotePermissionMode,
    /// 快照时是否连接。
    pub connected: bool,
    /// 最后处理的远程事件序列号。
    pub last_sequence_num: u64,
}

impl TeleportHandoffSnapshot {
    /// 校验快照是否可用于接管恢复。
    pub fn validate(&self) -> Result<(), RemoteError> {
        if self.session_id.trim().is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.teleportHandoffSessionIdCannotBeEmpty", &[]),
            });
        }
        if self.target.trim().is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.teleportHandoffTargetCannotBeEmpty", &[]),
            });
        }
        if self.permission_mode == RemotePermissionMode::Deny {
            return Err(RemoteError::PermissionDenied);
        }
        Ok(())
    }
}

/// Teleport 接管审计结果。
///
/// 该结果用于 CLI 重启、断线重连或远程会话接管前的纯数据校验；它不访问网络，
/// 只判断快照是否能安全接续当前会话高水位线。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportHandoffAudit {
    /// 快照是否通过基础校验。
    pub snapshot_valid: bool,
    /// 会话 ID 是否匹配当前会话。
    pub session_matches: bool,
    /// 权限是否允许接管。
    pub permission_allowed: bool,
    /// 快照是否处于连接态。
    pub connected: bool,
    /// 快照序号是否不落后于当前已处理序号。
    pub sequence_usable: bool,
    /// 当前已处理事件序号。
    pub current_sequence_num: u64,
    /// 快照保存的事件序号。
    pub snapshot_sequence_num: u64,
    /// 接管后下一条应请求的事件序号。
    pub resume_after_sequence_num: u64,
    /// 审计发现的问题。
    pub issues: Vec<String>,
}

impl TeleportHandoffAudit {
    /// 是否可安全接管。
    pub fn can_take_over(&self) -> bool {
        self.snapshot_valid
            && self.session_matches
            && self.permission_allowed
            && self.connected
            && self.sequence_usable
            && self.issues.is_empty()
    }
}

/// 审计 Teleport 会话接管快照。
///
/// `snapshot` 是待接管快照；`expected_session_id` 是当前 CLI/远程管理器期望的会话 ID；
/// `current_sequence_num` 是当前已经处理的事件流高水位线。返回值不会泄漏 secret。
pub fn audit_teleport_handoff(
    snapshot: &TeleportHandoffSnapshot,
    expected_session_id: &str,
    current_sequence_num: u64,
) -> TeleportHandoffAudit {
    let mut issues = Vec::new();
    let snapshot_valid = match snapshot.validate() {
        Ok(()) => true,
        Err(error) => {
            issues.push(error.to_string());
            false
        }
    };
    let session_matches = snapshot.session_id == expected_session_id;
    if !session_matches {
        issues.push(format!(
            "handoff_issue=session_id_mismatch: {}",
            t_with_params(
                "remote.teleportHandoffSessionIdMismatch",
                &[
                    ("expected", expected_session_id),
                    ("actual", &snapshot.session_id),
                ],
            )
        ));
    }
    let permission_allowed = snapshot.permission_mode != RemotePermissionMode::Deny;
    if !permission_allowed {
        issues.push(format!(
            "permission_mode=deny: {}",
            t_with_params("remote.teleportHandoffPermissionNotAllowed", &[])
        ));
    }
    if !snapshot.connected {
        issues.push(format!(
            "handoff_issue=snapshot_not_connected: {}",
            t_with_params("remote.teleportHandoffSnapshotNotConnected", &[])
        ));
    }
    let sequence_usable = snapshot.last_sequence_num >= current_sequence_num;
    if !sequence_usable {
        issues.push(format!(
            "handoff_issue=sequence_lagging: {}",
            t_with_params(
                "remote.teleportHandoffSequenceLagging",
                &[
                    ("current", &current_sequence_num.to_string()),
                    ("snapshot", &snapshot.last_sequence_num.to_string()),
                ],
            )
        ));
    }
    TeleportHandoffAudit {
        snapshot_valid,
        session_matches,
        permission_allowed,
        connected: snapshot.connected,
        sequence_usable,
        current_sequence_num,
        snapshot_sequence_num: snapshot.last_sequence_num,
        resume_after_sequence_num: snapshot.last_sequence_num.saturating_add(1),
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::{TeleportHandoffSnapshot, TeleportSession, audit_teleport_handoff};
    use crate::{RemotePermission, RemotePermissionMode, RemotePlatform};

    /// 校验 Windows 目标路径会归一化。
    #[test]
    fn teleport_normalizes_platform_target() {
        let session = TeleportSession::connect_for_platform(
            "host/a/b",
            RemotePlatform::Windows,
            RemotePermission {
                mode: RemotePermissionMode::Allow,
            },
        )
        .unwrap();
        assert_eq!(session.target, "host\\a\\b");
        assert!(session.snapshot().connected);
    }

    /// 校验 handoff 快照包含恢复所需的非 secret 元数据。
    #[test]
    fn teleport_handoff_snapshot_roundtrips_resume_metadata() {
        let session = TeleportSession::connect_for_platform(
            "host/a/b",
            RemotePlatform::Linux,
            RemotePermission {
                mode: RemotePermissionMode::Allow,
            },
        )
        .unwrap();

        let snapshot = session.handoff_snapshot("sess-1", 42).unwrap();
        assert_eq!(snapshot.session_id, "sess-1");
        assert_eq!(snapshot.last_sequence_num, 42);
        assert_eq!(snapshot.permission_mode, RemotePermissionMode::Allow);

        let restored = TeleportSession::restore_from_handoff(&snapshot).unwrap();
        assert_eq!(restored.target, "host/a/b");
        assert!(restored.connected);
        assert_eq!(restored.permission_mode, RemotePermissionMode::Allow);
    }

    /// 校验 handoff 快照拒绝缺失恢复关键字段。
    #[test]
    fn teleport_handoff_snapshot_rejects_invalid_resume_metadata() {
        let invalid = TeleportHandoffSnapshot {
            session_id: String::new(),
            target: "host".to_string(),
            platform: RemotePlatform::Linux,
            permission_mode: RemotePermissionMode::Allow,
            connected: true,
            last_sequence_num: 0,
        };
        assert!(invalid.validate().is_err());

        let denied = TeleportHandoffSnapshot {
            session_id: "sess-1".to_string(),
            target: "host".to_string(),
            platform: RemotePlatform::Linux,
            permission_mode: RemotePermissionMode::Deny,
            connected: true,
            last_sequence_num: 0,
        };
        assert!(matches!(
            denied.validate(),
            Err(crate::RemoteError::PermissionDenied)
        ));
    }

    /// 校验接管审计会接受可接续快照。
    #[test]
    fn teleport_handoff_audit_accepts_usable_snapshot() {
        let snapshot = TeleportHandoffSnapshot {
            session_id: "sess-1".to_string(),
            target: "host".to_string(),
            platform: RemotePlatform::Linux,
            permission_mode: RemotePermissionMode::Allow,
            connected: true,
            last_sequence_num: 42,
        };

        let audit = audit_teleport_handoff(&snapshot, "sess-1", 41);

        assert!(audit.can_take_over());
        assert_eq!(audit.resume_after_sequence_num, 43);
        assert!(audit.issues.is_empty());
    }

    /// 校验接管审计会记录会话、权限、连接态和序号问题。
    #[test]
    fn teleport_handoff_audit_reports_takeover_risks() {
        let snapshot = TeleportHandoffSnapshot {
            session_id: "sess-old".to_string(),
            target: "host".to_string(),
            platform: RemotePlatform::Linux,
            permission_mode: RemotePermissionMode::Deny,
            connected: false,
            last_sequence_num: 3,
        };

        let audit = audit_teleport_handoff(&snapshot, "sess-new", 5);

        assert!(!audit.can_take_over());
        assert!(!audit.snapshot_valid);
        assert!(!audit.session_matches);
        assert!(!audit.permission_allowed);
        assert!(!audit.connected);
        assert!(!audit.sequence_usable);
        assert!(
            audit
                .issues
                .iter()
                .any(|issue| issue.contains("permission_mode=deny"))
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|issue| issue.contains("session_id"))
        );
        assert!(
            audit
                .issues
                .iter()
                .any(|issue| issue.contains("handoff_issue=sequence_lagging"))
        );
    }
}
