use poem_i18n::{t, t_with_params};
use poem_sandbox::{
    FsAccessLevel, FsPolicy, NetworkAccessLevel, NetworkPolicy, ProxyConfig, SandboxPolicy,
};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SandboxExecutionOptions {
    pub enabled: bool,
    pub fail_if_unavailable: bool,
    pub allow_unsandboxed_commands: bool,
    pub excluded_commands: Vec<String>,
    pub policy: SandboxPolicy,
    /// 即使位于允许根目录内也必须拒绝读取的路径（settings `filesystem.denyRead`）。
    pub denied_read_roots: Vec<String>,
    /// 即使位于允许根目录内也必须拒绝写入的路径（settings `filesystem.denyWrite`）。
    pub denied_write_roots: Vec<String>,
}

impl SandboxExecutionOptions {
    pub fn disabled(workspace: &Path) -> Self {
        Self {
            enabled: false,
            fail_if_unavailable: false,
            allow_unsandboxed_commands: true,
            excluded_commands: Vec::new(),
            policy: workspace_policy(workspace),
            denied_read_roots: Vec::new(),
            denied_write_roots: Vec::new(),
        }
    }

    pub fn required(policy: SandboxPolicy) -> Self {
        Self {
            enabled: true,
            fail_if_unavailable: true,
            allow_unsandboxed_commands: false,
            excluded_commands: Vec::new(),
            policy,
            denied_read_roots: Vec::new(),
            denied_write_roots: Vec::new(),
        }
    }

    pub fn from_resolved_settings(value: Option<&Value>, workspace: &Path) -> Result<Self, String> {
        let Some(value) = value else {
            return Ok(Self::required(workspace_policy(workspace)));
        };
        let sandbox_value = value.get("sandbox").unwrap_or(value);
        if sandbox_value.is_null() {
            return Ok(Self::required(workspace_policy(workspace)));
        }
        for (section, allowed) in [
            (
                sandbox_value,
                &[
                    "enabled",
                    "failIfUnavailable",
                    "allowUnsandboxedCommands",
                    "excludedCommands",
                    "filesystem",
                    "network",
                    "permissionPreset",
                    "autoAllowBashIfSandboxed",
                    "enableWeakerNestedSandbox",
                    "enableWeakerNetworkIsolation",
                    "ignoreViolations",
                    "ripgrep",
                    "protectWorkspaceMetadata",
                ][..],
            ),
            (
                sandbox_value.get("network").unwrap_or(&Value::Null),
                &[
                    "allowedDomains",
                    "httpProxyPort",
                    "socksProxyPort",
                    "allowUnixSockets",
                    "allowAllUnixSockets",
                    "allowLocalBinding",
                    "allowManagedDomainsOnly",
                ][..],
            ),
            (
                sandbox_value.get("filesystem").unwrap_or(&Value::Null),
                &["allowRead", "allowWrite", "denyRead", "denyWrite"][..],
            ),
        ] {
            if let Some(object) = section.as_object() {
                if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
                    return Err(format!("Unknown sandbox setting: {key}"));
                }
            }
        }
        // `ripgrep` 覆盖只是搜索性能调优，不影响隔离边界，因此忽略而不是报错。
        // 只有会**削弱隔离**的控制才 fail-closed；纯便利开关（例如
        // autoAllowBashIfSandboxed）忽略即可，否则会让常见配置直接不可用。
        for pointer in [
            "/enableWeakerNestedSandbox",
            "/enableWeakerNetworkIsolation",
            "/network/allowAllUnixSockets",
            "/network/allowLocalBinding",
            "/network/allowManagedDomainsOnly",
        ] {
            if sandbox_value
                .pointer(pointer)
                .is_some_and(|value| value != &Value::Bool(false) && !value.is_null())
            {
                return Err(format!("Unsupported sandbox control: {pointer}"));
            }
        }
        for pointer in ["/network/allowUnixSockets", "/ignoreViolations"] {
            if sandbox_value.pointer(pointer).is_some_and(|value| {
                !value.is_null() && value.as_array().is_none_or(|items| !items.is_empty())
            }) {
                return Err(format!("Unsupported sandbox control: {pointer}"));
            }
        }
        let settings: ResolvedSandboxSettings = serde_json::from_value(sandbox_value.clone())
            .map_err(|error| {
                let error_str = error.to_string();
                t_with_params("shell.sandbox.configInvalid", &[("error", &error_str)])
            })?;
        // 沙箱化是安全默认值。有意需要主机执行的用户必须
        // 显式禁用它，而不是继承未沙箱化的进程范围默认值。
        let enabled = settings.enabled.unwrap_or(true);
        let allow_unsandboxed_commands = settings.allow_unsandboxed_commands.unwrap_or(false);
        // 当沙箱显式启用时，默认 fail_if_unavailable = true（失败即关闭，不静默降级到裸执行）。
        // 仅当用户显式传了 allow_unsandboxed_commands=true 时，才允许静默降级。
        // 显式禁用沙盒时不默认要求可用；未指定 enabled 仍采用安全默认值 true。
        let fail_if_unavailable = settings
            .fail_if_unavailable
            .unwrap_or(enabled && !allow_unsandboxed_commands);

        if fail_if_unavailable && allow_unsandboxed_commands {
            return Err(t("shell.sandbox.failIfUnavailableConflict"));
        }
        if !enabled && fail_if_unavailable {
            return Err(t("shell.sandbox.failIfUnavailableRequiresEnabled"));
        }

        let mut policy = workspace_policy(workspace);
        if let Some(protect) = settings.protect_workspace_metadata {
            policy.protect_workspace_metadata = protect;
        }
        let (denied_read_roots, denied_write_roots) =
            apply_filesystem_settings(&mut policy, settings.filesystem, workspace)?;
        apply_network_settings(&mut policy, settings.network)?;

        Ok(Self {
            enabled,
            fail_if_unavailable,
            allow_unsandboxed_commands,
            excluded_commands: settings.excluded_commands,
            policy,
            denied_read_roots,
            denied_write_roots,
        })
    }

    pub fn command_is_excluded(&self, command: &str) -> bool {
        let command = command.trim();
        self.excluded_commands
            .iter()
            .any(|pattern| wildcard_match(pattern.trim(), command))
    }

    /// Registration preflight only; the executor checks the policy again before
    /// every launch. Windows also checks the default interpreter in isolation:
    /// a supported policy shape does not imply that its CLR/runtime can start.
    pub fn command_tools_available(&self) -> bool {
        self.denied_read_roots.is_empty()
            && self.denied_write_roots.is_empty()
            && (!self.enabled
                || self.allow_unsandboxed_commands
                || (poem_sandbox::SandboxManager::new().has_backend_for_policy(&self.policy)
                    && self.command_runtime_available()))
    }

    fn command_runtime_available(&self) -> bool {
        #[cfg(windows)]
        if self.policy.filesystem.level != FsAccessLevel::Full {
            return crate::windows_runtime_probe::default_shell_available();
        }
        true
    }

    /// Apply interpreter readiness per tool, so one broken CLR does not remove
    /// a working native command tool or advertise an unusable PowerShell tool.
    pub fn shell_tools_available(&self, shell: crate::ShellKind) -> bool {
        if !self.command_tools_available() {
            return false;
        }
        #[cfg(windows)]
        if self.enabled
            && !self.allow_unsandboxed_commands
            && self.policy.filesystem.level != FsAccessLevel::Full
        {
            return shell.try_sandbox_program_and_args("").is_some();
        }
        let _ = shell;
        true
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ResolvedSandboxSettings {
    enabled: Option<bool>,
    protect_workspace_metadata: Option<bool>,
    fail_if_unavailable: Option<bool>,
    allow_unsandboxed_commands: Option<bool>,
    excluded_commands: Vec<String>,
    network: Option<ResolvedNetworkSettings>,
    filesystem: Option<ResolvedFilesystemSettings>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ResolvedNetworkSettings {
    allowed_domains: Vec<String>,
    http_proxy_port: Option<u16>,
    socks_proxy_port: Option<u16>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ResolvedFilesystemSettings {
    allow_write: Vec<String>,
    deny_write: Vec<String>,
    deny_read: Vec<String>,
    allow_read: Vec<String>,
}

fn workspace_policy(workspace: &Path) -> SandboxPolicy {
    let workspace = absolute_path(workspace, workspace)
        .to_string_lossy()
        .to_string();
    let mut policy = SandboxPolicy::moderate();
    // 工作区元数据保护默认开启（`.git/hooks`、`.poem` 等在可写工作区内只读）。
    policy.protect_workspace_metadata = true;
    policy.protected_subpaths = poem_sandbox::default_protected_subpaths();
    policy.filesystem = FsPolicy {
        level: FsAccessLevel::ReadWrite,
        readable_roots: vec![workspace.clone()],
        writable_roots: vec![workspace],
    };
    policy.network = NetworkPolicy {
        level: NetworkAccessLevel::Disabled,
        allowed_hosts: Vec::new(),
        denied_hosts: vec!["*".to_string()],
        proxy: None,
    };
    policy
}

fn apply_filesystem_settings(
    policy: &mut SandboxPolicy,
    settings: Option<ResolvedFilesystemSettings>,
    workspace: &Path,
) -> Result<(Vec<String>, Vec<String>), String> {
    let Some(settings) = settings else {
        return Ok((Vec::new(), Vec::new()));
    };
    let normalize = |path: &String| {
        absolute_path(Path::new(path), workspace)
            .to_string_lossy()
            .to_string()
    };
    policy
        .filesystem
        .readable_roots
        .extend(settings.allow_read.iter().map(normalize));
    policy
        .filesystem
        .writable_roots
        .extend(settings.allow_write.iter().map(normalize));
    deduplicate(&mut policy.filesystem.readable_roots);
    deduplicate(&mut policy.filesystem.writable_roots);
    // deny 规则在允许根目录内部再次收紧访问。它们由工具执行层与
    // 路径守卫强制执行，而不是让整份配置失败。
    let mut denied_read: Vec<String> = settings.deny_read.iter().map(normalize).collect();
    let mut denied_write: Vec<String> = settings.deny_write.iter().map(normalize).collect();
    deduplicate(&mut denied_read);
    deduplicate(&mut denied_write);
    Ok((denied_read, denied_write))
}

fn apply_network_settings(
    policy: &mut SandboxPolicy,
    settings: Option<ResolvedNetworkSettings>,
) -> Result<(), String> {
    let Some(settings) = settings else {
        return Ok(());
    };
    if settings.socks_proxy_port.is_some() {
        return Err(t("shell.sandbox.socksProxyUnsupported"));
    }
    policy.network.allowed_hosts = settings.allowed_domains;
    policy.network.denied_hosts.clear();
    policy.network.level = if policy.network.allowed_hosts.is_empty() {
        NetworkAccessLevel::Disabled
    } else {
        NetworkAccessLevel::Restricted
    };
    if let Some(port) = settings.http_proxy_port {
        let proxy = format!("http://127.0.0.1:{port}");
        policy.network.proxy = Some(ProxyConfig::new().with_http(&proxy).with_https(proxy));
    }
    Ok(())
}

fn absolute_path(path: &Path, workspace: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    }
}

fn deduplicate(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let (mut pattern_index, mut value_index) = (0, 0);
    let (mut star_index, mut star_value_index) = (None, 0);
    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == b'?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
            star_index = Some(pattern_index);
            pattern_index += 1;
            star_value_index = value_index;
        } else if let Some(star) = star_index {
            pattern_index = star + 1;
            star_value_index += 1;
            value_index = star_value_index;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unsupported_active_controls_fail_closed_in_both_frontends() {
        for config in [
            json!({"network":{"allowUnixSockets":["/tmp/socket"]}}),
            json!({"network":{"allowLocalBinding":true}}),
            json!({"enableWeakerNestedSandbox":true}),
        ] {
            assert!(
                SandboxExecutionOptions::from_resolved_settings(Some(&config), Path::new("."))
                    .is_err()
            );
        }
    }

    #[test]
    fn metadata_protection_requires_a_boolean_setting() {
        for value in [json!("false"), json!(0), json!([]), json!({})] {
            for config in [
                json!({"protectWorkspaceMetadata": value}),
                json!({"sandbox": {"protectWorkspaceMetadata": value}}),
            ] {
                assert!(
                    SandboxExecutionOptions::from_resolved_settings(Some(&config), Path::new("."))
                        .is_err(),
                    "invalid metadata protection setting was accepted: {config}"
                );
            }
        }
    }

    #[test]
    fn metadata_protection_preserves_defaults_and_explicit_booleans() {
        for (config, expected) in [
            (json!({}), true),
            (json!({"protectWorkspaceMetadata": null}), true),
            (json!({"protectWorkspaceMetadata": true}), true),
            (json!({"protectWorkspaceMetadata": false}), false),
        ] {
            for config in [config.clone(), json!({"sandbox": config})] {
                let options =
                    SandboxExecutionOptions::from_resolved_settings(Some(&config), Path::new("."))
                        .unwrap();
                assert_eq!(
                    options.policy.protect_workspace_metadata, expected,
                    "{config}"
                );
            }
        }
    }

    #[test]
    fn resolved_settings_build_workspace_policy() {
        let workspace = Path::new("C:/workspace");
        let options = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({
                "enabled": true,
                "failIfUnavailable": true,
                "filesystem": {"allowWrite": ["output"], "allowRead": ["shared"]},
                "network": {"allowedDomains": ["api.example.com"], "httpProxyPort": 8080}
            })),
            workspace,
        )
        .unwrap();

        assert!(options.enabled);
        assert!(options.fail_if_unavailable);
        assert_eq!(options.policy.network.level, NetworkAccessLevel::Restricted);
        assert_eq!(options.policy.network.allowed_hosts, ["api.example.com"]);
        assert!(options.policy.network.proxy.is_some());
        assert!(
            options
                .policy
                .filesystem
                .writable_roots
                .iter()
                .any(|path| path.ends_with("workspace\\output")
                    || path.ends_with("workspace/output"))
        );
    }

    #[test]
    fn missing_settings_require_workspace_sandbox() {
        let workspace = Path::new("C:/workspace");
        let options = SandboxExecutionOptions::from_resolved_settings(None, workspace).unwrap();

        assert!(options.enabled);
        assert!(options.fail_if_unavailable);
        assert!(!options.allow_unsandboxed_commands);
        assert_eq!(options.policy.network.level, NetworkAccessLevel::Disabled);
        assert_eq!(
            options.policy.filesystem.writable_roots,
            [workspace.to_string_lossy().to_string()]
        );
    }

    #[test]
    fn sandbox_can_only_be_disabled_explicitly() {
        let options = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({"enabled": false})),
            Path::new("C:/workspace"),
        )
        .unwrap();

        assert!(!options.enabled);
        assert!(!options.fail_if_unavailable);
    }

    #[test]
    fn empty_settings_preserve_secure_default() {
        let options = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({})),
            Path::new("C:/workspace"),
        )
        .unwrap();

        assert!(options.enabled);
        assert!(options.fail_if_unavailable);
        assert!(!options.allow_unsandboxed_commands);
    }

    #[test]
    fn conflicting_fail_closed_and_unsandboxed_settings_are_rejected() {
        let result = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": true
            })),
            Path::new("."),
        );
        assert!(result.is_err());
    }

    #[test]
    fn fail_closed_requires_sandbox_to_be_enabled() {
        let result = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({
                "enabled": false,
                "failIfUnavailable": true
            })),
            Path::new("."),
        );
        assert!(result.is_err());
    }

    #[test]
    fn deny_paths_are_honored_rather_than_rejected() {
        let options = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({
                "enabled": true,
                "filesystem": { "denyRead": ["secrets"], "denyWrite": ["out"] }
            })),
            Path::new("C:/workspace"),
        )
        .expect("deny rules are enforced, so the config must be accepted");
        assert_eq!(options.denied_read_roots.len(), 1);
        assert!(options.denied_read_roots[0].ends_with("secrets"));
        assert_eq!(options.denied_write_roots.len(), 1);
        assert!(options.denied_write_roots[0].ends_with("out"));
    }

    #[test]
    fn excluded_commands_support_wildcards() {
        let options = SandboxExecutionOptions {
            excluded_commands: vec!["docker *".to_string(), "git status".to_string()],
            ..SandboxExecutionOptions::disabled(Path::new("."))
        };
        assert!(options.command_is_excluded("docker compose up"));
        assert!(options.command_is_excluded("git status"));
        assert!(!options.command_is_excluded("git diff"));
    }
}
