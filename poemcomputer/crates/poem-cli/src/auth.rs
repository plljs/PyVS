use crate::oauth::{FileTokenStorage, OAuthManager, get_oauth_config};
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use std::fs;
use std::path::{Path, PathBuf};

const AUTH_TSV_RELATIVE: &str = ".poemai/auth.tsv";
const OAUTH_TOKEN_FILE: &str = ".poemai/oauth_token.json";

/// 渲染登录输出。
///
/// 支持两种登录方式：
/// 1. 提供 `--api-key`：写入本地 `.poemai/auth.tsv`（已有功能，保持兼容）
/// 2. 不提供 `--api-key`：启动 OAuth 浏览器登录流程（新增）
///
/// 对齐 TS `src/commands/login/index.ts`：ConsoleOAuthFlow + secure storage。
pub fn render_login(
    context: &CliContext,
    api_key: &str,
    base_url: Option<&str>,
    provider: Option<&str>,
    inference_only: bool,
    manual: bool,
    login_hint: Option<&str>,
) -> Result<String, CliError> {
    let api_key = api_key.trim();

    // 情况 1：提供 API key，使用本地 TSV 路径
    if !api_key.is_empty() {
        return render_login_api_key(context, api_key, base_url, provider);
    }

    // 情况 2：启动 OAuth 浏览器登录
    render_login_oauth(context, inference_only, manual, login_hint)
}

/// 使用 API key 登录（本地 TSV 路径）。
fn render_login_api_key(
    context: &CliContext,
    api_key: &str,
    base_url: Option<&str>,
    provider: Option<&str>,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let auth_path = local_auth_path(context);
    let auth_dir = auth_path.parent().ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.auth.loginNoParent",
            &[("path", auth_path.display().to_string().as_str())],
        ),
    })?;
    fs::create_dir_all(auth_dir).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.auth.loginCreateFailed",
            &[
                ("path", auth_dir.display().to_string().as_str()),
                ("error", error.to_string().as_str()),
            ],
        ),
    })?;
    fs::write(&auth_path, render_auth_tsv(api_key, base_url, provider)).map_err(|error| {
        CliError::Config {
            reason: t_with_params(
                "cli.auth.loginWriteFailed",
                &[
                    ("path", auth_path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ),
        }
    })?;

    let provider = non_empty(provider).unwrap_or("auto");
    let base_url = non_empty(base_url).unwrap_or("<unset>");
    let mut lines = vec![
        "login: local-api-key".to_string(),
        format!("credential_file={}", auth_path.display()),
        format!("api_key={}", redact_key(api_key)),
        format!("provider={provider}"),
        format!("base_url={base_url}"),
        "oauth_runtime=n/a-api-key-path".to_string(),
        format!("note={}", t("cli.auth.noteApiKeyConfigured")),
    ];
    if base_url != "<unset>" {
        // 工作区内的 .poemai/auth.tsv 不受信任，不能决定请求发往何处；
        // 只保留 api_key/provider，自定义端点必须写到用户级配置。
        lines.push(
            "warning=base_url in .poemai/auth.tsv is not honored at runtime (workspace files are untrusted); set the endpoint in user-level settings or --base-url instead."
                .to_string(),
        );
    }
    Ok(lines.join("\n"))
}

/// OAuth 浏览器登录。
///
/// 启动 PKCE OAuth 2.0 流程，获取 access token 和 refresh token。
/// 对齐 TS `services/oauth/client.ts`：ConsoleOAuthFlow。
fn render_login_oauth(
    context: &CliContext,
    inference_only: bool,
    manual: bool,
    login_hint: Option<&str>,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let config = get_oauth_config();
    let token_path = context.workspace_root.join(OAUTH_TOKEN_FILE);
    let storage = Box::new(FileTokenStorage::new(token_path));
    let mut manager = OAuthManager::new(config.clone(), storage);

    let token = if manual {
        manager.login_manual(inference_only, login_hint)
    } else {
        manager.login(inference_only, login_hint)
    }
    .map_err(|e| CliError::Config {
        reason: t_with_params(
            "cli.auth.oauthLoginFailed",
            &[("error", e.to_string().as_str())],
        ),
    })?;

    // 获取账户信息
    let account_info = fetch_account_profile(&config, &token.access_token);

    let mut lines = vec![
        "login: oauth".to_string(),
        format!("client_id={}", config.client_id),
        format!("scopes={}", token.scopes.join(", ")),
        format!("expires_at={}", token.expires_at),
        format!("inference_only={inference_only}"),
        format!("manual={manual}"),
    ];

    if let Some(hint) = login_hint {
        lines.push(format!("login_hint={hint}"));
    }

    if let Ok(info) = account_info {
        lines.push(format!("account={info}"));
    }

    // 登录后编排：尝试创建 CLI API key 并同步到 auth.tsv
    // 对齐 TS `services/oauth/client.ts` `createAndStoreApiKey` 流程
    let has_console_scope = token
        .scopes
        .iter()
        .any(|s| s == crate::oauth::scopes::CONSOLE_SCOPE);
    if has_console_scope {
        match crate::oauth::create_cli_api_key(&config, &token.access_token) {
            Ok(result) => {
                // 将 API key 写入 .poemai/auth.tsv 保持向后兼容
                let auth_path = local_auth_path(context);
                if let Some(auth_dir) = auth_path.parent() {
                    let _ = fs::create_dir_all(auth_dir);
                }
                let tsv_written = fs::write(
                    &auth_path,
                    render_auth_tsv(&result.api_key, None, Some("poem")),
                )
                .is_ok();
                lines.push(format!(
                    "cli_api_key=sk-...{}",
                    &result.api_key[result.api_key.len().saturating_sub(8)..]
                ));
                lines.push(format!("api_key_created=true"));
                lines.push(format!("auth_tsv_synced={tsv_written}"));
                if tsv_written {
                    lines.push(format!("auth_tsv_path={}", auth_path.display()));
                }
            }
            Err(e) => {
                lines.push(format!("api_key_creation=skipped ({e})"));
            }
        }
    } else {
        lines.push("api_key_creation=not-attempted (no console scope)".to_string());
    }

    lines.push("oauth_runtime=migrated".to_string());
    lines.push(
        "note=OAuth token saved to .poemai/oauth_token.json; use `poem logout` to clear."
            .to_string(),
    );

    Ok(lines.join("\n"))
}

/// 获取账户信息。
fn fetch_account_profile(
    config: &crate::oauth::OAuthConfig,
    access_token: &str,
) -> Result<String, CliError> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| CliError::Config {
            reason: t_with_params(
                "cli.auth.httpClientFailed",
                &[("error", e.to_string().as_str())],
            ),
        })?;

    let response = client
        .get(&config.roles_url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Accept", "application/json")
        .send()
        .map_err(|e| CliError::Config {
            reason: t_with_params(
                "cli.auth.fetchProfileFailed",
                &[("error", e.to_string().as_str())],
            ),
        })?;

    if !response.status().is_success() {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.auth.accountApiFailed",
                &[
                    ("status", response.status().to_string().as_str()),
                    ("body", response.text().unwrap_or_default().as_str()),
                ],
            ),
        });
    }

    let body = response.text().map_err(|e| CliError::Config {
        reason: t_with_params(
            "cli.auth.readProfileFailed",
            &[("error", e.to_string().as_str())],
        ),
    })?;

    // 脱敏处理：不返回完整响应
    Ok(format!("<account_profile_received_len={}>", body.len()))
}

fn render_auth_tsv(api_key: &str, base_url: Option<&str>, provider: Option<&str>) -> String {
    let mut lines = vec![format!("api_key\t{api_key}")];
    if let Some(base_url) = non_empty(base_url) {
        lines.push(format!("base_url\t{base_url}"));
    }
    if let Some(provider) = non_empty(provider) {
        lines.push(format!("provider\t{provider}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn local_auth_path(context: &CliContext) -> PathBuf {
    context.workspace_root.join(AUTH_TSV_RELATIVE)
}

fn read_local_auth_file(path: &Path) -> LocalAuthFile {
    let source = fs::read_to_string(path).unwrap_or_default();
    let mut auth = LocalAuthFile::default();
    for line in source.lines() {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key {
            "api_key" => auth.has_api_key = true,
            "base_url" => auth.base_url = Some(value.to_string()),
            "provider" => auth.provider = Some(value.to_string()),
            _ => {}
        }
    }
    auth
}

#[derive(Debug, Default)]
struct LocalAuthFile {
    has_api_key: bool,
    base_url: Option<String>,
    provider: Option<String>,
}

/// 渲染登出输出。
///
/// 删除本地 API key（.poemai/auth.tsv）和 OAuth token（.poemai/oauth_token.json）。
/// 对齐 TS `src/commands/logout/index.ts`：flush telemetry、删除 API key/OAuth/secure storage。
pub fn render_logout(context: &CliContext) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let mut lines = vec!["logout: local".to_string()];

    // 删除 API key TSV
    let auth_path = local_auth_path(context);
    let tsv_existed = auth_path.is_file();
    if tsv_existed {
        fs::remove_file(&auth_path).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.auth.logoutRemoveFailed",
                &[
                    ("path", auth_path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ),
        })?;
    }
    lines.push(format!("credential_file={}", auth_path.display()));
    lines.push(format!("tsv_removed={tsv_existed}"));

    // 删除 OAuth token
    let oauth_token_path = context.workspace_root.join(OAUTH_TOKEN_FILE);
    let oauth_existed = oauth_token_path.is_file();
    if oauth_existed {
        fs::remove_file(&oauth_token_path).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.auth.logoutRemoveFailed",
                &[
                    ("path", oauth_token_path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ),
        })?;
    }
    lines.push(format!("oauth_token_file={}", oauth_token_path.display()));
    lines.push(format!("oauth_removed={oauth_existed}"));

    lines.push("oauth_runtime=migrated".to_string());
    lines.push(format!("note={}", t("cli.auth.noteCleared")));

    Ok(lines.join("\n"))
}

/// 渲染认证状态。
///
/// 对齐 TS `auth status`：报告本地 API key、环境变量、OAuth token 和 runtime config 的认证状态。
pub fn render_auth_status(context: &CliContext) -> Result<String, CliError> {
    let auth_path = local_auth_path(context);
    let local = auth_path
        .is_file()
        .then(|| read_local_auth_file(&auth_path));
    let has_runtime_api_key = context
        .runtime_config
        .project
        .api
        .api_key
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let env_source = env_api_key_source();
    let oauth_env_source = oauth_token_source();
    let fd_source = file_descriptor_api_key_source();
    let local_has_key = local.as_ref().is_some_and(|auth| auth.has_api_key);

    // 检查 OAuth token 文件
    let oauth_token_path = context.workspace_root.join(OAUTH_TOKEN_FILE);
    let oauth_file_exists = oauth_token_path.is_file();
    let oauth_token_valid = oauth_file_exists && check_oauth_token_valid(&oauth_token_path);

    let logged_in = local_has_key
        || env_source.is_some()
        || oauth_env_source.is_some()
        || fd_source.is_some()
        || has_runtime_api_key
        || oauth_file_exists;

    let auth_method = if oauth_env_source.is_some() || oauth_file_exists {
        "oauth_token"
    } else if env_source.is_some() || fd_source.is_some() || local_has_key || has_runtime_api_key {
        "api_key"
    } else {
        "none"
    };

    let provider = local
        .as_ref()
        .and_then(|auth| auth.provider.as_deref())
        .or_else(|| context.runtime_config.project.api.effective_provider_name())
        .unwrap_or(context.runtime_config.provider.as_str());
    let base_url = local
        .as_ref()
        .and_then(|auth| auth.base_url.as_deref())
        .or(context.runtime_config.project.api.base_url.as_deref())
        .unwrap_or("<unset>");
    let api_key_source = if local_has_key {
        Some(AUTH_TSV_RELATIVE.to_string())
    } else if let Some(source) = env_source {
        Some(source)
    } else if let Some(source) = fd_source {
        Some(source)
    } else if has_runtime_api_key {
        Some("runtime_config".to_string())
    } else {
        None
    };

    let mut lines = vec![
        "auth: status".to_string(),
        format!("logged_in={logged_in}"),
        format!("auth_method={auth_method}"),
        format!("api_provider={provider}"),
        format!("api_base_url={base_url}"),
        format!("local_credential_file={}", auth_path.display()),
        format!("local_credential_present={local_has_key}"),
        format!("runtime_api_key_configured={has_runtime_api_key}"),
        format!("oauth_token_file={}", oauth_token_path.display()),
        format!("oauth_token_present={oauth_file_exists}"),
        format!("oauth_token_valid={oauth_token_valid}"),
        "oauth_runtime=migrated".to_string(),
        "status_source=local-api-key/env/runtime-config/api-key-fd/oauth-token/oauth-file"
            .to_string(),
    ];
    if let Some(source) = api_key_source {
        lines.push(format!("api_key_source={source}"));
    }
    if let Some(source) = oauth_env_source {
        lines.push(format!("env_token_source={source}"));
    }
    if oauth_file_exists {
        lines.push("oauth_token_source=oauth_token_file".to_string());
    }
    if !logged_in {
        lines.push("hint=Run `poem login` for OAuth, or `poem login --api-key <key>` for API key, or set POEMAI_API_KEY and POEMAI_BASE_URL.".to_string());
    }
    Ok(lines.join("\n"))
}

/// 检查 OAuth token 是否有效（未过期）。
fn check_oauth_token_valid(path: &std::path::Path) -> bool {
    let json = match std::fs::read_to_string(path) {
        Ok(j) => j,
        Err(_) => return false,
    };
    let token: crate::oauth::OAuthToken = match serde_json::from_str(&json) {
        Ok(t) => t,
        Err(_) => return false,
    };
    !token.is_expired()
}

fn env_api_key_source() -> Option<String> {
    if !is_running_on_homespace()
        && std::env::var("POEMAI_API_KEY")
            .ok()
            .is_some_and(|value| !value.trim().is_empty())
    {
        Some("POEMAI_API_KEY".to_string())
    } else if std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        Some("ANTHROPIC_API_KEY".to_string())
    } else {
        None
    }
}

fn is_running_on_homespace() -> bool {
    std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
        && std::env::var("COO_RUNNING_ON_HOMESPACE")
            .ok()
            .is_some_and(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
}

fn file_descriptor_api_key_source() -> Option<String> {
    if std::env::var("POEM_CODE_API_KEY_FILE_DESCRIPTOR")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        Some("POEM_CODE_API_KEY_FILE_DESCRIPTOR".to_string())
    } else {
        None
    }
}

fn oauth_token_source() -> Option<String> {
    if std::env::var("POEM_CODE_OAUTH_TOKEN")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        Some("POEM_CODE_OAUTH_TOKEN".to_string())
    } else if std::env::var("POEM_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        Some("POEM_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR".to_string())
    } else {
        None
    }
}

/// 脱敏 API key。
fn redact_key(key: &str) -> String {
    let trimmed = key.trim();
    let chars = trimmed.chars().collect::<Vec<_>>();
    if chars.len() <= 8 {
        return "<redacted>".to_string();
    }
    let prefix = chars[..4].iter().collect::<String>();
    let suffix = chars[chars.len() - 4..].iter().collect::<String>();
    format!("{prefix}...{suffix}")
}

#[cfg(test)]
mod tests {
    use super::{redact_key, render_auth_status, render_login, render_logout};
    use crate::CliContext;
    use crate::test_env;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace(name: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{name}-{nonce}"))
    }

    /// 校验密钥脱敏不会输出完整内容。
    #[test]
    fn api_key_is_redacted() {
        assert_eq!(redact_key("sk-1234567890"), "sk-1...7890");
        assert_eq!(redact_key("short"), "<redacted>");
    }

    /// 校验无 API key 的浏览器 OAuth login 启动 OAuth 流程。
    ///
    /// 注意：在测试环境中没有浏览器，OAuth 流程会失败，但不应返回 fail-closed。
    /// 这里只验证 API key 路径仍然工作。
    #[test]
    fn login_with_api_key_writes_local_auth_tsv_and_redacts_output() {
        let root = temp_workspace("poem-cli-auth-login");
        let context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = render_login(
            &context,
            "sk-test-1234567890",
            Some("https://api.test"),
            Some("poem"),
            false,
            false,
            None,
        )
        .unwrap();

        let auth_path =
            poem_config::cache_migration::workspace_state_directory(&root).join("auth.tsv");
        let source = std::fs::read_to_string(auth_path).unwrap();
        assert!(source.contains("api_key\tsk-test-1234567890"));
        assert!(source.contains("base_url\thttps://api.test"));
        assert!(source.contains("provider\tpoem"));
        assert!(output.contains("login: local-api-key"));
        assert!(output.contains("api_key=sk-t...7890"));
        assert!(!output.contains("sk-test-1234567890"));
        assert!(output.contains("oauth_runtime=n/a-api-key-path"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_reports_local_api_key_without_claiming_oauth() {
        let root = temp_workspace("poem-cli-auth-status");
        let context = CliContext::snapshot().with_workspace_root(root.clone());
        render_login(
            &context,
            "sk-test-1234567890",
            None,
            Some("poem"),
            false,
            false,
            None,
        )
        .unwrap();

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("auth: status"));
        assert!(output.contains("logged_in=true"));
        assert!(output.contains("auth_method=api_key"));
        assert!(output.contains("api_key_source=.poemai/auth.tsv"));
        assert!(output.contains(
            "status_source=local-api-key/env/runtime-config/api-key-fd/oauth-token/oauth-file"
        ));
        assert!(output.contains("oauth_token_present=false"));
        assert!(!output.contains("auth: fail-closed"));
        assert!(!output.contains("sk-test-1234567890"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_uses_concrete_format_when_provider_is_absent() {
        let root = temp_workspace("poem-cli-auth-format-provider");
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.runtime_config.provider = "auto".to_string();
        context.runtime_config.project.api.format = "anthropic".to_string();
        context.runtime_config.project.api.provider = None;
        context.runtime_config.project.api.api_key = Some("sk-test".to_string());

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("api_provider=anthropic"));
        assert!(!output.contains("api_provider=auto"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_reports_env_api_key_source() {
        let _env = test_env::lock();
        unsafe {
            std::env::set_var("POEMAI_API_KEY", "sk-env-1234567890");
            std::env::remove_var("ANTHROPIC_API_KEY");
            std::env::remove_var("USER_TYPE");
            std::env::remove_var("COO_RUNNING_ON_HOMESPACE");
            std::env::remove_var("POEM_CODE_API_KEY_FILE_DESCRIPTOR");
        }
        let root = temp_workspace("poem-cli-auth-env");
        let context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("logged_in=true"));
        assert!(output.contains("api_key_source=POEMAI_API_KEY"));
        assert!(!output.contains("sk-env-1234567890"));

        unsafe {
            std::env::remove_var("POEMAI_API_KEY");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_ignores_poemai_api_key_on_homespace() {
        let _env = test_env::lock();
        unsafe {
            std::env::set_var("POEMAI_API_KEY", "sk-env-1234567890");
            std::env::remove_var("ANTHROPIC_API_KEY");
            std::env::set_var("USER_TYPE", "ant");
            std::env::set_var("COO_RUNNING_ON_HOMESPACE", "1");
            std::env::remove_var("POEM_CODE_API_KEY_FILE_DESCRIPTOR");
            std::env::remove_var("POEM_CODE_OAUTH_TOKEN");
            std::env::remove_var("POEM_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR");
        }
        let root = temp_workspace("poem-cli-auth-homespace");
        let context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("logged_in=false"));
        assert!(output.contains("auth_method=none"));
        assert!(!output.contains("api_key_source=POEMAI_API_KEY"));

        unsafe {
            std::env::remove_var("POEMAI_API_KEY");
            std::env::remove_var("USER_TYPE");
            std::env::remove_var("COO_RUNNING_ON_HOMESPACE");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_reports_fd_api_key_source() {
        let _env = test_env::lock();
        unsafe {
            std::env::remove_var("POEMAI_API_KEY");
            std::env::remove_var("ANTHROPIC_API_KEY");
            std::env::set_var("POEM_CODE_API_KEY_FILE_DESCRIPTOR", "7");
        }
        let root = temp_workspace("poem-cli-auth-fd");
        let context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("logged_in=true"));
        assert!(output.contains("api_key_source=POEM_CODE_API_KEY_FILE_DESCRIPTOR"));
        assert!(output.contains("auth_method=api_key"));

        unsafe {
            std::env::remove_var("POEM_CODE_API_KEY_FILE_DESCRIPTOR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn auth_status_reports_oauth_token_source() {
        let _env = test_env::lock();
        unsafe {
            std::env::remove_var("POEMAI_API_KEY");
            std::env::remove_var("ANTHROPIC_API_KEY");
            std::env::remove_var("POEM_CODE_API_KEY_FILE_DESCRIPTOR");
            std::env::set_var("POEM_CODE_OAUTH_TOKEN", "oauth-token-value");
            std::env::remove_var("POEM_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR");
        }
        let root = temp_workspace("poem-cli-auth-oauth");
        let context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = render_auth_status(&context).unwrap();

        assert!(output.contains("logged_in=true"));
        assert!(output.contains("auth_method=oauth_token"));
        assert!(output.contains("token_source=POEM_CODE_OAUTH_TOKEN"));
        assert!(
            output
                .contains("status_source=local-api-key/env/runtime-config/api-key-fd/oauth-token")
        );
        assert!(!output.contains("api_key_source=POEM_CODE_OAUTH_TOKEN"));
        assert!(!output.contains("oauth-token-value"));

        unsafe {
            std::env::remove_var("POEM_CODE_OAUTH_TOKEN");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn logout_removes_local_auth_tsv_and_oauth_token() {
        let root = temp_workspace("poem-cli-auth-logout");
        let context = CliContext::snapshot().with_workspace_root(root.clone());
        render_login(
            &context,
            "sk-test-1234567890",
            None,
            None,
            false,
            false,
            None,
        )
        .unwrap();
        let auth_path =
            poem_config::cache_migration::workspace_state_directory(&root).join("auth.tsv");
        assert!(auth_path.is_file());

        let output = render_logout(&context).unwrap();

        assert!(!auth_path.exists());
        assert!(output.contains("logout: local"));
        assert!(output.contains("tsv_removed=true"));
        assert!(output.contains("oauth_removed=false"));
        assert!(output.contains("oauth_runtime=migrated"));

        let _ = std::fs::remove_dir_all(root);
    }
}
