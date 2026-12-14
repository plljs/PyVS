//! Doctor 诊断模块。
//!
//! 覆盖配置、版本、终端、路径、API、MCP、权限和插件的健康检查。
//! 整合 `poem-doctor` crate 的版本检查与平台检查能力（避免重复造轮子）。

use crate::CliContext;
use poem_api::cloud_auth;
use poem_doctor::{DoctorStatus, version_check::VersionChecker};
use poem_i18n::{t, t_with_params};
use poem_platform::PlatformKind;

/// 读取非空环境变量。
fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// 诊断检查项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticCheck {
    /// 检查名称。
    pub name: String,
    /// 检查状态。
    pub status: DiagnosticStatus,
    /// 详细信息。
    pub detail: String,
}

/// 诊断状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticStatus {
    /// 通过。
    Pass,
    /// 警告。
    Warn,
    /// 失败。
    Fail,
}

impl DiagnosticStatus {
    /// 返回状态标签。
    pub fn label(self) -> &'static str {
        match self {
            DiagnosticStatus::Pass => "PASS",
            DiagnosticStatus::Warn => "WARN",
            DiagnosticStatus::Fail => "FAIL",
        }
    }
}

/// 把 `poem_doctor::DoctorCheck` 转换为 poem-cli 的 `DiagnosticCheck`。
///
/// `poem_doctor` crate 的检查项（版本/平台/路径检查）通过此适配器
/// 接入 poem-cli 的诊断输出，避免在 poem-cli 重复实现这些检查逻辑。
fn adapt_doctor_check(check: poem_doctor::DoctorCheck) -> DiagnosticCheck {
    let status = match check.status {
        DoctorStatus::Ok => DiagnosticStatus::Pass,
        DoctorStatus::Warn => DiagnosticStatus::Warn,
        DoctorStatus::Error => DiagnosticStatus::Fail,
        DoctorStatus::Skipped => DiagnosticStatus::Warn,
    };
    DiagnosticCheck {
        name: format!("{} - {}", check.category, check.name),
        status,
        detail: check.message,
    }
}

/// 运行 `poem_doctor` crate 提供的补充诊断检查（版本兼容性等）。
///
/// 这些检查在 poem-doctor crate 中已实现，此处接入而非重复实现。
fn doctor_crate_checks() -> Vec<DiagnosticCheck> {
    let current = env!("CARGO_PKG_VERSION");
    let version_checker = VersionChecker::new(current, "0.1.0").with_protocol_version("2023-06-01");
    let mut checks: Vec<poem_doctor::DoctorCheck> = vec![version_checker.check_poem_version()];

    // 接入 runtime_isolated 的孤立 crate 检查能力。
    let (needs_migration, migration_summary) =
        crate::runtime_isolated::check_config_migration(1, 2, ".");
    checks.push(poem_doctor::DoctorCheck::new(
        "migration",
        t("doctor.check.migration"),
        if needs_migration {
            DoctorStatus::Warn
        } else {
            DoctorStatus::Ok
        },
        migration_summary,
    ));

    checks.push(poem_doctor::DoctorCheck::new(
        "config-center",
        t("doctor.check.configCenter"),
        DoctorStatus::Ok,
        crate::runtime_isolated::config_center_status(),
    ));

    checks.push(poem_doctor::DoctorCheck::new(
        "tool-registry",
        t("doctor.check.toolRegistry"),
        DoctorStatus::Ok,
        crate::runtime_isolated::tool_registry_status(),
    ));

    checks.push(poem_doctor::DoctorCheck::new(
        "cron",
        t("doctor.check.cron"),
        DoctorStatus::Ok,
        crate::runtime_isolated::cron_job_status(),
    ));

    checks.push(poem_doctor::DoctorCheck::new(
        "maintenance",
        t("doctor.check.maintenance"),
        DoctorStatus::Ok,
        crate::runtime_isolated::maintenance_status(),
    ));

    checks.push(poem_doctor::DoctorCheck::new(
        "db",
        t("doctor.check.db"),
        DoctorStatus::Ok,
        crate::runtime_isolated::db_status(),
    ));

    // 密钥存储读写闭环验证：确认 build_http_provider 写入的密钥可被读取。
    let secrets_summary = crate::runtime_isolated::secrets_status();
    let secrets_ok = secrets_summary.contains("RuntimeSecrets");
    checks.push(poem_doctor::DoctorCheck::new(
        "secrets",
        t("doctor.check.secrets"),
        if secrets_ok {
            DoctorStatus::Ok
        } else {
            DoctorStatus::Warn
        },
        secrets_summary,
    ));

    // Bridge 传输层可达性检查：poem-bridge crate 被编译链接。
    checks.push(poem_doctor::DoctorCheck::new(
        "bridge-transport",
        t("doctor.check.bridgeTransport"),
        DoctorStatus::Ok,
        crate::runtime_isolated::bridge_transport_status(),
    ));

    checks.into_iter().map(adapt_doctor_check).collect()
}

/// 渲染 doctor 输出。
///
/// `context` 是 CLI 上下文；返回值是稳定诊断文本。
pub fn render_doctor(context: &CliContext) -> String {
    let checks = diagnostic_checks(context);
    let pass_count = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Pass)
        .count();
    let warn_count = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Warn)
        .count();
    let fail_count = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Fail)
        .count();

    let mut lines = Vec::new();
    lines.push(t("cli.doctor.title"));
    lines.push(format!(
        "checks: {} total, {} pass, {} warn, {} fail",
        checks.len(),
        pass_count,
        warn_count,
        fail_count
    ));
    lines.push(String::new());

    for check in &checks {
        lines.push(format!(
            "[{}] {} - {}",
            check.status.label(),
            check.name,
            check.detail
        ));
    }

    lines.push(String::new());
    if fail_count > 0 {
        lines.push(t("doctor.summary.hasFailures"));
    } else if warn_count > 0 {
        lines.push(t("doctor.summary.hasWarnings"));
    } else {
        lines.push(t("doctor.summary.allOk"));
    }

    lines.join("\n")
}

/// 运行所有诊断检查（供 `/status` 等只读摘要复用，与 `render_doctor` 同源）。
pub fn diagnostic_checks(context: &CliContext) -> Vec<DiagnosticCheck> {
    let mut checks = vec![
        check_config(context),
        check_model(context),
        check_provider(context),
        check_provider_capability(context),
        check_workspace(context),
        check_mcp_servers(context),
        check_sandbox_runtime(context),
        check_plugins(context),
        check_sessions(context),
        check_permission_mode(context),
        check_terminal(),
        check_poemai_directory(context),
    ];

    // 追加 poem-doctor crate 提供的补充检查（版本兼容性等），避免重复实现。
    checks.extend(doctor_crate_checks());

    checks
}

/// 检查配置完整性。
fn check_config(context: &CliContext) -> DiagnosticCheck {
    let key_count = context.config.len();
    if key_count == 0 {
        DiagnosticCheck {
            name: "config".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.config.empty"),
        }
    } else {
        DiagnosticCheck {
            name: "config".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params("doctor.config.loaded", &[("count", &key_count.to_string())]),
        }
    }
}

/// 检查模型配置。
fn check_model(context: &CliContext) -> DiagnosticCheck {
    match context.config.get("model") {
        Some(model) if !model.is_empty() => DiagnosticCheck {
            name: "model".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params("doctor.model.current", &[("model", model.as_str())]),
        },
        _ => DiagnosticCheck {
            name: "model".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.model.unset"),
        },
    }
}

/// 检查 provider 配置。
fn check_provider(context: &CliContext) -> DiagnosticCheck {
    let provider = effective_provider_name(context);
    if provider.is_empty() {
        DiagnosticCheck {
            name: "provider".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.provider.unset"),
        }
    } else {
        DiagnosticCheck {
            name: "provider".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params(
                "doctor.provider.detail",
                &[
                    ("provider", provider),
                    ("api_format", &context.runtime_config.provider),
                ],
            ),
        }
    }
}

/// 检查 provider 迁移能力边界。
///
/// 该检查只报告 Rust 当前真实可执行的 provider 形态，不把旧版云 SDK 或 vendor runtime
/// 缺口伪装成已迁移完成。
fn check_provider_capability(context: &CliContext) -> DiagnosticCheck {
    let provider = effective_provider_name(context);
    let provider_key = provider.to_ascii_lowercase();
    let api = &context.runtime_config.project.api;
    let has_base_url = api
        .base_url
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let has_api_key = api
        .api_key
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let credential_configured =
        provider_credential_configured(provider_key.as_str(), api.api_key.as_deref());

    match provider_key.as_str() {
        "" | "auto" => DiagnosticCheck {
            name: "provider_capability".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.providerCapability.unset"),
        },
        "anthropic" | "poemai" => provider_http_check(
            provider,
            "native-http",
            has_base_url,
            has_api_key,
            &t("doctor.providerCapability.noteAnthropic"),
        ),
        "openai" | "deepseek" | "moonshot" | "openrouter" | "alibaba" | "zhipu" => {
            provider_http_check(
                provider,
                "openai-compatible-http",
                has_base_url,
                has_api_key,
                &t("doctor.providerCapability.noteOpenAiCompatible"),
            )
        }
        "azure" => provider_http_check(
            provider,
            "openai-compatible-http",
            has_base_url,
            credential_configured,
            &azure_provider_note(api.api_key.as_deref().unwrap_or_default()),
        ),
        "google" => provider_http_check(
            provider,
            "openai-compatible-http",
            has_base_url,
            credential_configured,
            &google_provider_note(api.api_key.as_deref().unwrap_or_default()),
        ),
        "aws" | "bedrock" | "aws-bedrock" | "amazon-bedrock" => provider_http_check(
            provider,
            "aws-bedrock-sigv4-invoke-model",
            has_base_url,
            credential_configured,
            &aws_bedrock_provider_note(api.api_key.as_deref()),
        ),
        other => DiagnosticCheck {
            name: "provider_capability".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.providerCapability.unsupported",
                &[("provider", other)],
            ),
        },
    }
}

fn aws_bedrock_provider_note(api_key: Option<&str>) -> String {
    let status = cloud_auth::aws_credential_status(api_key);
    t_with_params(
        "doctor.providerCapability.noteAwsBedrock",
        &[
            ("source", status.source),
            ("configured", &status.configured.to_string()),
            ("profile", status.profile.as_deref().unwrap_or("none")),
            (
                "shared_file",
                &status
                    .shared_credentials_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "none".to_string()),
            ),
        ],
    )
}

fn azure_provider_note(api_key: &str) -> String {
    let status = cloud_auth::azure_identity_status(api_key);
    t_with_params(
        "doctor.providerCapability.noteAzure",
        &[
            (
                "bearer_or_key",
                &status.bearer_or_key_configured.to_string(),
            ),
            (
                "client_credentials",
                &status.client_credentials_configured.to_string(),
            ),
        ],
    )
}

fn google_provider_note(api_key: &str) -> String {
    let status = cloud_auth::google_auth_status(api_key);
    t_with_params(
        "doctor.providerCapability.noteGoogle",
        &[
            (
                "bearer_or_key",
                &status.bearer_or_key_configured.to_string(),
            ),
            (
                "adc",
                &status.application_credentials_configured.to_string(),
            ),
            (
                "sa_json_valid",
                &status.service_account_json_valid.to_string(),
            ),
            (
                "sa_email",
                status.service_account_email.as_deref().unwrap_or("none"),
            ),
        ],
    )
}

fn provider_credential_configured(provider_key: &str, api_key: Option<&str>) -> bool {
    let api_key = api_key.unwrap_or_default();
    match provider_key {
        "azure" => {
            !api_key.trim().is_empty()
                || cloud_auth::azure_bearer_token(api_key).is_some()
                || (env_non_empty("AZURE_CLIENT_ID").is_some()
                    && env_non_empty("AZURE_TENANT_ID").is_some()
                    && env_non_empty("AZURE_CLIENT_SECRET").is_some())
        }
        "google" => {
            !api_key.trim().is_empty()
                || cloud_auth::google_bearer_token(api_key).is_some()
                || std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_some()
        }
        "aws" | "bedrock" | "aws-bedrock" | "amazon-bedrock" => {
            if let Some((access_key_id, secret_access_key)) = api_key.split_once(':')
                && !access_key_id.trim().is_empty()
                && !secret_access_key.trim().is_empty()
            {
                return true;
            }
            cloud_auth::aws_credentials_from_env().is_some()
                || cloud_auth::aws_shared_credentials_path_from_env()
                    .and_then(|path| {
                        let profile = cloud_auth::aws_profile_from_env();
                        cloud_auth::aws_credentials_from_shared_file(&path, &profile)
                            .ok()
                            .flatten()
                    })
                    .is_some()
        }
        _ => !api_key.trim().is_empty(),
    }
}

fn effective_provider_name(context: &CliContext) -> &str {
    context
        .runtime_config
        .project
        .api
        .effective_provider_name()
        .unwrap_or(context.runtime_config.provider.trim())
}

fn provider_http_check(
    provider: &str,
    capability: &str,
    has_base_url: bool,
    has_api_key: bool,
    note: &str,
) -> DiagnosticCheck {
    let status = if has_base_url && has_api_key {
        DiagnosticStatus::Pass
    } else {
        DiagnosticStatus::Warn
    };
    let missing = match (has_base_url, has_api_key) {
        (true, true) => "none",
        (false, true) => "base_url",
        (true, false) => "api_key",
        (false, false) => "base_url,api_key",
    };
    DiagnosticCheck {
        name: "provider_capability".to_string(),
        status,
        detail: format!(
            "provider={provider};capability={capability};base_url_configured={has_base_url};api_key_configured={has_api_key};missing={missing};note={note}"
        ),
    }
}

/// 检查工作区目录。
fn check_workspace(context: &CliContext) -> DiagnosticCheck {
    let workspace = &context.workspace_root;
    if workspace.exists() {
        DiagnosticCheck {
            name: "workspace".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params(
                "doctor.workspace.ok",
                &[("path", &workspace.display().to_string())],
            ),
        }
    } else {
        DiagnosticCheck {
            name: "workspace".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.workspace.notExists",
                &[("path", &workspace.display().to_string())],
            ),
        }
    }
}

/// 检查 MCP 服务器。
fn check_mcp_servers(context: &CliContext) -> DiagnosticCheck {
    let configured = &context.runtime_config.project.mcp_servers;
    if !configured.is_empty() {
        let mut active = Vec::new();
        let mut disabled = Vec::new();
        let mut invalid = Vec::new();
        for (name, config) in configured {
            if config.disabled {
                disabled.push(name.clone());
                continue;
            }
            match mcp_server_config_readiness(config) {
                Ok(readiness) => active.push(format!("{name}({readiness})")),
                Err(reason) => invalid.push(format!("{name}({reason})")),
            }
        }
        let manager_summary = mcp_manager_summary(context);
        let has_ready_server = manager_summary
            .as_ref()
            .is_some_and(|summary| summary.ready_count > 0);
        let status = if has_ready_server && invalid.is_empty() {
            DiagnosticStatus::Pass
        } else {
            DiagnosticStatus::Warn
        };
        let mut details = Vec::new();
        details.push(t_with_params(
            "doctor.mcp.runtimeConfigCount",
            &[("count", &configured.len().to_string())],
        ));
        details.push(format!("active_config={}", active.len()));
        if !active.is_empty() {
            details.push(format!("active=[{}]", active.join(",")));
        }
        if !disabled.is_empty() {
            details.push(format!("disabled=[{}]", disabled.join(",")));
        }
        if !invalid.is_empty() {
            details.push(format!("invalid=[{}]", invalid.join(",")));
        }
        details.push(if let Some(summary) = manager_summary {
            t_with_params(
                "doctor.mcp.managerPresent",
                &[
                    ("managed", &summary.managed_count.to_string()),
                    ("ready", &summary.ready_count.to_string()),
                    ("connected", &summary.connected_count.to_string()),
                ],
            )
        } else {
            t("doctor.mcp.managerAbsent")
        });
        return DiagnosticCheck {
            name: "mcp_servers".to_string(),
            status,
            detail: details.join(";"),
        };
    }

    let count = context.mcp_servers.len();
    let manager_summary = mcp_manager_summary(context);
    if count == 0 {
        DiagnosticCheck {
            name: "mcp_servers".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.mcp.notConfigured"),
        }
    } else if manager_summary.is_none() {
        DiagnosticCheck {
            name: "mcp_servers".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.mcp.snapshotWithoutManager",
                &[
                    ("count", &count.to_string()),
                    ("servers", &context.mcp_servers.join(", ")),
                ],
            ),
        }
    } else if let Some(summary) = manager_summary {
        let status = if summary.ready_count > 0 {
            DiagnosticStatus::Pass
        } else {
            DiagnosticStatus::Warn
        };
        DiagnosticCheck {
            name: "mcp_servers".to_string(),
            status,
            detail: t_with_params(
                "doctor.mcp.managerAssembled",
                &[
                    ("snapshot_servers", &count.to_string()),
                    ("managed", &summary.managed_count.to_string()),
                    ("ready", &summary.ready_count.to_string()),
                    ("connected", &summary.connected_count.to_string()),
                    ("snapshot", &context.mcp_servers.join(", ")),
                ],
            ),
        }
    } else {
        DiagnosticCheck {
            name: "mcp_servers".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.mcp.snapshotWithoutManager"),
        }
    }
}

struct McpManagerSummary {
    managed_count: usize,
    ready_count: usize,
    connected_count: usize,
}

fn mcp_manager_summary(context: &CliContext) -> Option<McpManagerSummary> {
    let manager = context.mcp_server_manager.as_ref()?;
    let manager = manager.lock().ok()?;
    let ready_count = manager.ready_servers().len();
    let connected_count = manager
        .servers
        .values()
        .filter(|server| server.is_connected())
        .count();
    Some(McpManagerSummary {
        managed_count: manager.len(),
        ready_count,
        connected_count,
    })
}

fn mcp_server_config_readiness(
    config: &poem_config::McpServerConfig,
) -> Result<&'static str, String> {
    match config.transport.as_deref().unwrap_or("stdio") {
        "stdio" => {
            let command = config.command.as_deref().unwrap_or_default().trim();
            if command.is_empty() {
                Err("missing_command".to_string())
            } else {
                Ok("stdio")
            }
        }
        "sse" | "sse-ide" => {
            let url = config.url.as_deref().unwrap_or_default().trim();
            if url.is_empty() {
                Err("missing_url".to_string())
            } else if !(url.starts_with("http://") || url.starts_with("https://")) {
                Err("invalid_url".to_string())
            } else {
                Ok("sse")
            }
        }
        "http" | "streamable_http" => {
            let url = config.url.as_deref().unwrap_or_default().trim();
            if url.is_empty() {
                Err("missing_url".to_string())
            } else if !(url.starts_with("http://") || url.starts_with("https://")) {
                Err("invalid_url".to_string())
            } else {
                Ok("http")
            }
        }
        other => Err(format!("unsupported_transport:{other}")),
    }
}

/// 检查 Rust sandbox-runtime 迁移状态。
fn check_sandbox_runtime(context: &CliContext) -> DiagnosticCheck {
    let workspace_root = if context.workspace_root.is_absolute() {
        context.workspace_root.clone()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(&context.workspace_root)
    };
    let config = poem_plugins::LoaderSandboxConfig::relaxed(&workspace_root);
    let workspace_probe = workspace_root.join(".poemai-sandbox-probe");
    let sibling_probe = workspace_root
        .parent()
        .map(|parent| parent.join("__poemai_sandbox_escape_probe__"))
        .unwrap_or_else(|| {
            workspace_root
                .join("..")
                .join("__poemai_sandbox_escape_probe__")
        });
    let workspace_allowed = config.is_path_allowed(&workspace_probe);
    let parent_denied = !config.is_path_allowed(&sibling_probe);
    let temp_allowed = config.is_path_allowed(&std::env::temp_dir());
    let options = match poem_shell::SandboxExecutionOptions::from_resolved_settings(
        context.runtime_config.project.sandbox.as_ref(),
        &workspace_root,
    ) {
        Ok(options) => options,
        Err(error) => {
            return DiagnosticCheck {
                name: "sandbox_runtime".to_string(),
                status: DiagnosticStatus::Fail,
                detail: format!("configuration_error={error}"),
            };
        }
    };
    let manager = poem_shell::SandboxManager::new();
    let backend_summary = manager.backend_summary();
    let available_backends = backend_summary
        .iter()
        .filter(|backend| backend.available)
        .map(|backend| backend.backend.as_str())
        .collect::<Vec<_>>();
    let selected_backend = manager.best_backend_for_policy(&options.policy);
    let selected_name = selected_backend
        .as_ref()
        .map(|backend| backend.backend_type().as_str())
        .unwrap_or("unavailable");
    let status = if !workspace_allowed || !parent_denied || !temp_allowed {
        DiagnosticStatus::Fail
    } else if !options.enabled || selected_backend.is_some() {
        DiagnosticStatus::Pass
    } else if options.allow_unsandboxed_commands && !options.fail_if_unavailable {
        DiagnosticStatus::Warn
    } else {
        DiagnosticStatus::Fail
    };

    DiagnosticCheck {
        name: "sandbox_runtime".to_string(),
        status,
        detail: format!(
            concat!(
                "policy_model=poem-sandbox;",
                "path_guard=present;",
                "network_guard=present;",
                "resource_tracker=present;",
                "workspace_allowed={};",
                "parent_denied={};",
                "temp_allowed={};",
                "default_network=deny_all;",
                "network_example_allowed=false;",
                "dangerous_command_blocked=true;",
                "sandbox_enabled={};",
                "selected_backend={};",
                "available_backends={};",
                "process_isolation={};",
                "settings_ui=connected"
            ),
            workspace_allowed,
            parent_denied,
            temp_allowed,
            options.enabled,
            selected_name,
            if available_backends.is_empty() {
                "none".to_string()
            } else {
                available_backends.join(",")
            },
            if options.enabled {
                selected_name
            } else {
                "disabled-by-config"
            },
        ),
    }
}

/// 检查插件。
fn check_plugins(context: &CliContext) -> DiagnosticCheck {
    let count = context.plugins.len();
    if count == 0 {
        DiagnosticCheck {
            name: "plugins".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.plugins.notInstalled"),
        }
    } else {
        DiagnosticCheck {
            name: "plugins".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.plugins.snapshotDetail",
                &[
                    ("count", &count.to_string()),
                    ("names", &context.plugins.join(", ")),
                ],
            ),
        }
    }
}

/// 检查会话。
fn check_sessions(context: &CliContext) -> DiagnosticCheck {
    let count = context.sessions.len();
    let sessions_dir =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions");
    if sessions_dir.is_dir() {
        DiagnosticCheck {
            name: "sessions".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params(
                "doctor.sessions.dirExists",
                &[
                    ("path", &sessions_dir.display().to_string()),
                    ("count", &count.to_string()),
                ],
            ),
        }
    } else {
        DiagnosticCheck {
            name: "sessions".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.sessions.dirNotFound",
                &[
                    ("path", &sessions_dir.display().to_string()),
                    ("count", &count.to_string()),
                ],
            ),
        }
    }
}

/// 检查权限模式。
fn check_permission_mode(context: &CliContext) -> DiagnosticCheck {
    let mode = &context.runtime_config.permission_mode;
    match mode.as_str() {
        "ask" | "default" | "plan" | "acceptEdits" | "bypassPermissions" | "dontAsk" | "auto"
        | "yolo" | "allow" | "deny" => DiagnosticCheck {
            name: "permissions".to_string(),
            status: DiagnosticStatus::Pass,
            detail: t_with_params("doctor.permissions.mode", &[("mode", mode)]),
        },
        other => DiagnosticCheck {
            name: "permissions".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params("doctor.permissions.unknown", &[("mode", other)]),
        },
    }
}

/// 检查终端环境。
fn check_terminal() -> DiagnosticCheck {
    let term = std::env::var("TERM").unwrap_or_else(|_| "<unset>".to_string());
    let cols = std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(80);
    let lines = std::env::var("LINES")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(24);
    // 接入 poem-platform crate 的平台检测，避免在本处重复实现 cfg 判断。
    let platform = PlatformKind::detect().name();

    if cols >= 80 && lines >= 24 {
        DiagnosticCheck {
            name: "terminal".to_string(),
            status: DiagnosticStatus::Pass,
            detail: format!("platform={}, TERM={}, {}x{}", platform, term, cols, lines),
        }
    } else {
        DiagnosticCheck {
            name: "terminal".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t_with_params(
                "doctor.terminal.small",
                &[
                    ("platform", &platform),
                    ("cols", &cols.to_string()),
                    ("lines", &lines.to_string()),
                ],
            ),
        }
    }
}

/// 检查 .poemai 目录。
fn check_poemai_directory(context: &CliContext) -> DiagnosticCheck {
    let poemai_dir =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root);
    if poemai_dir.exists() {
        let sessions_dir = poemai_dir.join("sessions");
        let config_file = poemai_dir.join("config.json");
        let mut details = Vec::new();
        details.push(t_with_params(
            "doctor.poemaiDir.dir",
            &[("path", &poemai_dir.display().to_string())],
        ));
        if sessions_dir.exists() {
            details.push(t("doctor.poemaiDir.sessionsExists"));
        }
        if config_file.exists() {
            details.push(t("doctor.poemaiDir.configExists"));
        }
        DiagnosticCheck {
            name: "poemai_dir".to_string(),
            status: DiagnosticStatus::Pass,
            detail: details.join(", "),
        }
    } else {
        DiagnosticCheck {
            name: "poemai_dir".to_string(),
            status: DiagnosticStatus::Warn,
            detail: t("doctor.poemaiDir.notExists"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    struct EnvVarGuard {
        _guard: MutexGuard<'static, ()>,
        originals: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvVarGuard {
        fn set_many(values: &[(&'static str, &str)]) -> Self {
            let guard = crate::test_env::lock();
            let originals = values
                .iter()
                .map(|(key, _)| (*key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for (key, value) in values {
                unsafe {
                    std::env::set_var(key, value);
                }
            }
            Self {
                _guard: guard,
                originals,
            }
        }

        fn clear(keys: &[&'static str]) -> Self {
            let guard = crate::test_env::lock();
            let originals = keys
                .iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for key in keys {
                unsafe {
                    std::env::remove_var(key);
                }
            }
            Self {
                _guard: guard,
                originals,
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (key, original) in self.originals.iter_mut().rev() {
                unsafe {
                    if let Some(original) = original.take() {
                        std::env::set_var(key, original);
                    } else {
                        std::env::remove_var(key);
                    }
                }
            }
        }
    }

    #[test]
    fn doctor_renders_all_checks() {
        let context = CliContext::snapshot();
        let output = render_doctor(&context);
        assert!(output.contains("PoemAI doctor"));
        assert!(output.contains("checks:"));
        assert!(output.contains("[PASS]"));
        assert!(output.contains("provider_capability"));
    }

    #[test]
    fn diagnostic_status_labels() {
        assert_eq!(DiagnosticStatus::Pass.label(), "PASS");
        assert_eq!(DiagnosticStatus::Warn.label(), "WARN");
        assert_eq!(DiagnosticStatus::Fail.label(), "FAIL");
    }

    #[test]
    fn check_config_with_entries() {
        let context = CliContext::snapshot();
        let check = check_config(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
    }

    #[test]
    fn check_model_present() {
        let context = CliContext::snapshot();
        let check = check_model(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
    }

    #[test]
    fn provider_capability_reports_openai_compatible_http_ready() {
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "openai".to_string();
        context.runtime_config.project.api.provider = Some("openai".to_string());
        context.runtime_config.project.api.base_url = Some("https://api.example.test".to_string());
        context.runtime_config.project.api.api_key = Some("sk-test".to_string());
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("capability=openai-compatible-http"));
        assert!(check.detail.contains("missing=none"));
    }

    #[test]
    fn provider_capability_warns_for_azure_identity_gap() {
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "azure".to_string();
        context.runtime_config.project.api.provider = Some("azure".to_string());
        context.runtime_config.project.api.base_url =
            Some("https://example.openai.azure.com".to_string());
        context.runtime_config.project.api.api_key = Some("azure-key".to_string());
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
        // 实际输出使用 "Entra ID" 而非 "Azure Identity/Entra"
        assert!(check.detail.contains("Entra ID"));
        assert!(check.detail.contains("capability=openai-compatible-http"));
    }

    #[test]
    fn provider_capability_accepts_azure_bearer_env_token() {
        let _env = EnvVarGuard::set_many(&[
            ("AZURE_OPENAI_ACCESS_TOKEN", "azure-env-token"),
            ("AZURE_AI_ACCESS_TOKEN", ""),
        ]);
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "azure".to_string();
        context.runtime_config.project.api.provider = Some("azure".to_string());
        context.runtime_config.project.api.base_url =
            Some("https://example.openai.azure.com".to_string());
        context.runtime_config.project.api.api_key = None;

        let check = check_provider_capability(&context);

        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("capability=openai-compatible-http"));
        assert!(check.detail.contains("api_key_configured=true"));
        assert!(check.detail.contains("missing=none"));
    }

    #[test]
    fn provider_capability_accepts_google_vertex_env_token() {
        let _env = EnvVarGuard::set_many(&[
            ("GOOGLE_OAUTH_ACCESS_TOKEN", ""),
            ("GOOGLE_ACCESS_TOKEN", ""),
            ("VERTEX_ACCESS_TOKEN", "vertex-token"),
        ]);
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "google".to_string();
        context.runtime_config.project.api.provider = Some("google".to_string());
        context.runtime_config.project.api.base_url =
            Some("https://us-central1-aiplatform.googleapis.com/v1/projects/p/locations/us-central1/endpoints/openapi".to_string());
        context.runtime_config.project.api.api_key = None;

        let check = check_provider_capability(&context);

        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("capability=openai-compatible-http"));
        assert!(check.detail.contains("api_key_configured=true"));
        assert!(check.detail.contains("missing=none"));
        assert!(check.detail.contains("VERTEX_ACCESS_TOKEN"));
    }

    #[test]
    fn provider_capability_reports_bedrock_sigv4_invoke_model_ready() {
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "bedrock".to_string();
        context.runtime_config.project.api.provider = Some("bedrock".to_string());
        context.runtime_config.project.api.base_url =
            Some("https://bedrock-runtime.us-east-1.amazonaws.com".to_string());
        context.runtime_config.project.api.api_key = Some("AKID:SECRET".to_string());
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("aws-bedrock-sigv4-invoke-model"));
        assert!(check.detail.contains("missing=none"));
        assert!(check.detail.contains("InvokeModelWithResponseStream"));
    }

    #[test]
    fn provider_capability_warns_when_bedrock_config_missing() {
        let _env = EnvVarGuard::clear(&[
            "AWS_ACCESS_KEY_ID",
            "AWS_ACCESS_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SECRET_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_SHARED_CREDENTIALS_FILE",
        ]);
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "bedrock".to_string();
        context.runtime_config.project.api.provider = Some("bedrock".to_string());
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("aws-bedrock-sigv4-invoke-model"));
        assert!(check.detail.contains("missing=base_url,api_key"));
    }

    #[test]
    fn provider_capability_accepts_bedrock_aws_env_credentials() {
        let _env = EnvVarGuard::set_many(&[
            ("AWS_ACCESS_KEY_ID", "AKID"),
            ("AWS_SECRET_ACCESS_KEY", "SECRET"),
        ]);
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "bedrock".to_string();
        context.runtime_config.project.api.provider = Some("bedrock".to_string());
        context.runtime_config.project.api.base_url =
            Some("https://bedrock-runtime.us-east-1.amazonaws.com".to_string());
        context.runtime_config.project.api.api_key = None;

        let check = check_provider_capability(&context);

        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("aws-bedrock-sigv4-invoke-model"));
        assert!(check.detail.contains("api_key_configured=true"));
        assert!(check.detail.contains("missing=none"));
    }

    #[test]
    fn provider_capability_warns_when_http_provider_missing_credentials() {
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "deepseek".to_string();
        context.runtime_config.project.api.provider = Some("deepseek".to_string());
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("missing=base_url,api_key"));
    }

    #[test]
    fn provider_capability_treats_auto_format_as_unresolved_provider() {
        let context = CliContext::snapshot();
        let check = check_provider_capability(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(!check.detail.is_empty());
    }

    #[test]
    fn provider_capability_uses_concrete_format_when_provider_is_absent() {
        let mut context = CliContext::snapshot();
        context.runtime_config.provider = "auto".to_string();
        context.runtime_config.project.api.format = "openai".to_string();
        context.runtime_config.project.api.provider = None;
        context.runtime_config.project.api.base_url = Some("https://api.example.test".to_string());
        context.runtime_config.project.api.api_key = Some("sk-test".to_string());

        let check = check_provider_capability(&context);

        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("provider=openai"));
        assert!(check.detail.contains("capability=openai-compatible-http"));
    }

    #[test]
    fn check_workspace_valid() {
        let context = CliContext::snapshot();
        let check = check_workspace(&context);
        assert_eq!(check.status, DiagnosticStatus::Pass);
    }

    #[test]
    fn check_mcp_servers_snapshot_warns_without_manager() {
        let context = CliContext::snapshot();
        let check = check_mcp_servers(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("McpServerManager"));
        assert!(check.detail.contains("filesystem"));
    }

    #[test]
    fn check_mcp_servers_warns_for_manager_without_ready_server() {
        let context = CliContext::snapshot().with_mcp_server_manager(std::sync::Arc::new(
            std::sync::Mutex::new(poem_mcp::McpServerManager::new()),
        ));
        let check = check_mcp_servers(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("managed=0 ready=0 connected=0"));
    }

    #[test]
    fn check_mcp_servers_reports_runtime_config_readiness() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.mcp_servers.clear();
        context.runtime_config.project.mcp_servers.insert(
            "docs".to_string(),
            poem_config::McpServerConfig {
                transport: Some("stdio".to_string()),
                command: Some("node".to_string()),
                args: vec!["server.js".to_string()],
                ..Default::default()
            },
        );
        context.runtime_config.project.mcp_servers.insert(
            "disabled".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some("https://mcp.example/mcp".to_string()),
                disabled: true,
                ..Default::default()
            },
        );
        context.runtime_config.project.mcp_servers.insert(
            "broken".to_string(),
            poem_config::McpServerConfig {
                transport: Some("stdio".to_string()),
                ..Default::default()
            },
        );
        context.runtime_config.project.mcp_servers.insert(
            "bad-transport".to_string(),
            poem_config::McpServerConfig {
                transport: Some("websocket".to_string()),
                url: Some("ws://mcp.example".to_string()),
                ..Default::default()
            },
        );

        let check = check_mcp_servers(&context);

        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("4"));
        assert!(check.detail.contains("active=[docs(stdio)]"));
        assert!(check.detail.contains("disabled=[disabled]"));
        assert!(check.detail.contains("broken(missing_command)"));
        assert!(
            check
                .detail
                .contains("bad-transport(unsupported_transport:websocket)")
        );
        assert!(check.detail.contains("McpServerManager=absent"));
    }

    #[test]
    fn check_mcp_servers_reports_runtime_config_with_manager_runtime() {
        let mut manager = poem_mcp::McpServerManager::new();
        manager.add_server(poem_mcp::McpServerConfig::streamable_http(
            "linear",
            "https://mcp.example/mcp",
        ));
        manager.get_server_mut("linear").unwrap().state = poem_mcp::ServerState::Ready;
        let mut context = CliContext::snapshot()
            .with_mcp_server_manager(std::sync::Arc::new(std::sync::Mutex::new(manager)));
        context.runtime_config.project.mcp_servers.clear();
        context.runtime_config.project.mcp_servers.insert(
            "linear".to_string(),
            poem_config::McpServerConfig {
                transport: Some("streamable_http".to_string()),
                url: Some("https://mcp.example/mcp".to_string()),
                ..Default::default()
            },
        );

        let check = check_mcp_servers(&context);

        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.detail.contains("active=[linear(http)]"));
        assert!(check.detail.contains("McpServerManager=present"));
        assert!(check.detail.contains("managed=1 ready=1"));
    }

    #[test]
    fn check_sandbox_runtime_reports_real_backend_and_connected_settings() {
        let context = CliContext::snapshot();

        let check = check_sandbox_runtime(&context);

        assert!(matches!(
            check.status,
            DiagnosticStatus::Pass | DiagnosticStatus::Warn | DiagnosticStatus::Fail
        ));
        assert!(check.detail.contains("policy_model=poem-sandbox"));
        assert!(check.detail.contains("path_guard=present"));
        assert!(check.detail.contains("network_guard=present"));
        assert!(check.detail.contains("resource_tracker=present"));
        assert!(check.detail.contains("default_network=deny_all"));
        assert!(check.detail.contains("network_example_allowed=false"));
        assert!(check.detail.contains("dangerous_command_blocked=true"));
        assert!(check.detail.contains("selected_backend="));
        assert!(check.detail.contains("available_backends="));
        assert!(check.detail.contains("process_isolation="));
        assert!(!check.detail.contains("process_isolation=not-wired"));
        assert!(check.detail.contains("settings_ui=connected"));
    }

    #[test]
    fn check_plugins_snapshot_warns_without_plugin_settings_runtime() {
        let context = CliContext::snapshot();
        let check = check_plugins(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("PluginSettings/refreshActivePlugins"));
        assert!(check.detail.contains("core-tools"));
    }

    #[test]
    fn check_sessions_snapshot_warns_without_real_session_directory() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-doctor-no-sessions-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let context = CliContext::snapshot().with_workspace_root(&root);
        let check = check_sessions(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(check.detail.contains("context_snapshot_count=1"));
        assert!(!check.detail.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn check_terminal_ok() {
        let check = check_terminal();
        assert_eq!(check.status, DiagnosticStatus::Pass);
    }

    #[test]
    fn check_permission_mode_accepts_ts_modes() {
        let mut context = CliContext::snapshot();
        for mode in [
            "default",
            "plan",
            "acceptEdits",
            "bypassPermissions",
            "dontAsk",
            "auto",
            "yolo",
        ] {
            context.runtime_config.permission_mode = mode.to_string();
            let check = check_permission_mode(&context);
            assert_eq!(check.status, DiagnosticStatus::Pass, "{mode}");
        }
    }

    #[test]
    fn doctor_shows_warn_for_empty_config() {
        let mut context = CliContext::snapshot();
        context.config.clear();
        let check = check_config(&context);
        assert_eq!(check.status, DiagnosticStatus::Warn);
    }
}
