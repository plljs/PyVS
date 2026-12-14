use poem_i18n::t_with_params;

/// 远程连接前置条件输入。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemotePreconditions {
    /// 是否存在会话 ID。
    pub has_session_id: bool,
    /// 是否存在 API base URL。
    pub has_api_base_url: bool,
    /// 是否存在组织 UUID。
    pub has_org_uuid: bool,
    /// 是否通过身份认证。
    pub authenticated: bool,
    /// 当前平台是否支持远程会话。
    pub supported_platform: bool,
    /// 是否允许网络。
    pub network_allowed: bool,
}

/// 前置条件检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePreconditionReport {
    /// 是否可以连接。
    pub ready: bool,
    /// 缺失项。
    pub missing: Vec<&'static str>,
}

/// 检查远程连接前置条件。
pub fn check_remote_preconditions(input: &RemotePreconditions) -> RemotePreconditionReport {
    let mut missing = Vec::new();
    if !input.has_session_id {
        missing.push("session_id");
    }
    if !input.has_api_base_url {
        missing.push("api_base_url");
    }
    if !input.has_org_uuid {
        missing.push("org_uuid");
    }
    if !input.authenticated {
        missing.push("auth");
    }
    if !input.supported_platform {
        missing.push("platform");
    }
    if !input.network_allowed {
        missing.push("network");
    }
    RemotePreconditionReport {
        ready: missing.is_empty(),
        missing,
    }
}

/// 远程会话进度视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSessionProgress {
    /// 状态标签。
    pub label: &'static str,
    /// 是否终态。
    pub terminal: bool,
    /// 是否可重试。
    pub retryable: bool,
}

/// 将会话状态映射为 UI/doctor 可复用的进度视图。
pub fn session_progress(state: crate::SessionState) -> RemoteSessionProgress {
    match state {
        crate::SessionState::Disconnected => RemoteSessionProgress {
            label: "disconnected",
            terminal: false,
            retryable: true,
        },
        crate::SessionState::Connecting => RemoteSessionProgress {
            label: "connecting",
            terminal: false,
            retryable: false,
        },
        crate::SessionState::Connected => RemoteSessionProgress {
            label: "connected",
            terminal: false,
            retryable: false,
        },
        crate::SessionState::Reconnecting => RemoteSessionProgress {
            label: "reconnecting",
            terminal: false,
            retryable: false,
        },
        crate::SessionState::Failed => RemoteSessionProgress {
            label: "failed",
            terminal: true,
            retryable: true,
        },
    }
}

/// 远程托管设置。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteManagedSettings {
    /// 允许的组织 UUID。
    pub allowed_orgs: Vec<String>,
    /// 允许的 API host。
    pub allowed_hosts: Vec<String>,
    /// 是否禁止 viewer-only 之外的交互。
    pub force_viewer_only: bool,
}

/// 托管设置安全审计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteManagedSettingsAudit {
    /// 是否允许。
    pub allowed: bool,
    /// 问题列表。
    pub issues: Vec<String>,
}

/// 校验远程托管设置和会话配置。
pub fn audit_managed_settings(
    settings: &RemoteManagedSettings,
    config: &crate::RemoteSessionConfig,
) -> RemoteManagedSettingsAudit {
    let mut issues = Vec::new();
    if !settings.allowed_orgs.is_empty() && !settings.allowed_orgs.contains(&config.org_uuid) {
        issues.push(t_with_params(
            "remote.orgNotInManagedAllowlist",
            &[("org", &config.org_uuid)],
        ));
    }
    if !settings.allowed_hosts.is_empty() {
        let host = extract_host(&config.api_base_url);
        if !settings
            .allowed_hosts
            .iter()
            .any(|allowed| allowed == &host)
        {
            issues.push(t_with_params(
                "remote.hostNotInManagedAllowlist",
                &[("host", &host)],
            ));
        }
    }
    if settings.force_viewer_only && !config.viewer_only {
        issues.push(t_with_params("remote.managedPolicyRequiresViewerOnly", &[]));
    }
    RemoteManagedSettingsAudit {
        allowed: issues.is_empty(),
        issues,
    }
}

fn extract_host(url: &str) -> String {
    let rest = url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    rest.split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReconnectConfig, RemoteSessionConfig, SessionState};

    fn config() -> RemoteSessionConfig {
        RemoteSessionConfig {
            session_id: "s1".to_string(),
            api_base_url: "https://api.example.com/v1".to_string(),
            org_uuid: "org-1".to_string(),
            viewer_only: false,
            reconnect_config: ReconnectConfig::default(),
        }
    }

    #[test]
    fn preconditions_report_missing_items() {
        let report = check_remote_preconditions(&RemotePreconditions {
            has_session_id: true,
            authenticated: true,
            supported_platform: true,
            network_allowed: true,
            ..Default::default()
        });
        assert!(!report.ready);
        assert_eq!(report.missing, vec!["api_base_url", "org_uuid"]);
    }

    #[test]
    fn progress_maps_failed_to_retryable_terminal() {
        let progress = session_progress(SessionState::Failed);
        assert_eq!(progress.label, "failed");
        assert!(progress.terminal);
        assert!(progress.retryable);
    }

    #[test]
    fn managed_settings_audit_blocks_unapproved_host() {
        let audit = audit_managed_settings(
            &RemoteManagedSettings {
                allowed_orgs: vec!["org-1".to_string()],
                allowed_hosts: vec!["api.allowed.com".to_string()],
                force_viewer_only: true,
            },
            &config(),
        );
        assert!(!audit.allowed);
        assert_eq!(audit.issues.len(), 2);
    }
}
