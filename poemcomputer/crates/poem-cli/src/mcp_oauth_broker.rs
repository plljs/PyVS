use crate::{CliContext, CliError};
use base64::Engine;
use poem_i18n::{t, t_with_params};
use poem_mcp::McpError;
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use poem_tools::additional_tools::{ConfiguredMcpAuthServer, McpAuthOutput, McpOAuthFlowStarter};
use rand::RngCore;
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const EXPIRY_SKEW_SECS: u64 = 60;
const MAX_CALLBACK_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OAuthServerMetadata {
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    registration_endpoint: Option<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OAuthClientCredentials {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OAuthTokenRecord {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    expires_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredOAuthBundle {
    server_url: String,
    redirect_uri: String,
    metadata: OAuthServerMetadata,
    client: OAuthClientCredentials,
    token: OAuthTokenRecord,
}

#[derive(Clone)]
pub(crate) struct NativeMcpOAuthFlowStarter {
    context: CliContext,
}

impl NativeMcpOAuthFlowStarter {
    pub(crate) fn new(context: CliContext) -> Self {
        Self { context }
    }
}

impl std::fmt::Debug for NativeMcpOAuthFlowStarter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeMcpOAuthFlowStarter")
            .finish_non_exhaustive()
    }
}

impl McpOAuthFlowStarter for NativeMcpOAuthFlowStarter {
    fn start_oauth(
        &self,
        server: &str,
        config: &ConfiguredMcpAuthServer,
    ) -> Result<McpAuthOutput, McpError> {
        let server_url = validated_server_url(config)?;
        let client = http_client()?;
        let metadata = discover_metadata(&self.context, &client, config, &server_url)?;
        let callback = BoundCallback::bind(config)?;
        let credentials = resolve_client(
            &self.context,
            &client,
            server,
            config,
            &server_url,
            &metadata,
            &callback.redirect_uri,
        )?;
        let verifier = random_urlsafe(64);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        let state = random_urlsafe(32);
        let scopes = requested_scopes(config, &metadata);
        let auth_url = authorization_url(
            &metadata,
            &credentials,
            &callback.redirect_uri,
            &challenge,
            &state,
            &scopes,
        )?;

        let context = self.context.clone();
        let server_name = server.to_string();
        std::thread::Builder::new()
            .name(format!("mcp-oauth-{server}"))
            .spawn(move || {
                let result = complete_flow(
                    &context,
                    &client,
                    &server_name,
                    &server_url,
                    callback,
                    metadata,
                    credentials,
                    verifier,
                    state,
                );
                if let Ok(mut controller) = context.mcp_runtime.lock() {
                    match result {
                        Ok(()) => {
                            controller.oauth_completed(
                                &server_name,
                                &McpAuthOutput {
                                    status: "authenticated".to_string(),
                                    message: format!("Authentication completed for {server_name}."),
                                    auth_url: None,
                                },
                            );
                            let _ = controller.reconnect(&context, &server_name);
                        }
                        Err(error) => controller.oauth_failed(
                            &server_name,
                            &McpError::InvalidInput {
                                reason: error.to_string(),
                            },
                        ),
                    }
                }
            })
            .map_err(|error| McpError::Io {
                context: t("cli.mcpOAuthStartCallbackThreadFailed"),
                description: error.to_string(),
            })?;
        Ok(McpAuthOutput::auth_url(server, auth_url))
    }
}

pub(crate) fn valid_access_token_for_server(
    context: &CliContext,
    server: &str,
    config: &ConfiguredMcpAuthServer,
) -> Result<Option<String>, CliError> {
    let Some(server_url) = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    else {
        return Ok(None);
    };
    let Some(mut bundle) = load_bundle(server, server_url)? else {
        return Ok(None);
    };
    if token_is_fresh(&bundle.token, now()) {
        return Ok(Some(bundle.token.access_token));
    }
    let Some(refresh_token) = bundle.token.refresh_token.clone() else {
        delete_bundle(server, server_url)?;
        return Ok(None);
    };
    check_network(context, &bundle.metadata.token_endpoint).map_err(mcp_to_cli)?;
    let mut form = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh_token.clone()),
        ("client_id", bundle.client.client_id.clone()),
    ];
    if let Some(secret) = bundle.client.client_secret.clone() {
        form.push(("client_secret", secret));
    }
    let response = post_form(
        &http_client().map_err(mcp_to_cli)?,
        "mcp_oauth_refresh",
        &bundle.metadata.token_endpoint,
        &form,
    )
    .map_err(mcp_to_cli)?;
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.parseMcpOAuthRefreshResponseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !status.is_success() {
        let code = value
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown_error");
        if matches!(
            code,
            "invalid_grant" | "invalid_refresh_token" | "expired_refresh_token"
        ) {
            delete_bundle(server, server_url)?;
            return Ok(None);
        }
        return Err(CliError::Config {
            reason: t_with_params("cli.mcpOAuthRefreshFailed", &[("code", code)]),
        });
    }
    bundle.token = parse_token(&value, Some(refresh_token)).map_err(mcp_to_cli)?;
    save_bundle(server, server_url, &bundle)?;
    Ok(Some(bundle.token.access_token))
}

/// 启动期只读查询：返回已保存且未过期的访问令牌。
///
/// 只读取 keychain，不刷新、不写盘、不删除 bundle；bundle 缺失、解析失败或已过期
/// 一律返回 `None`（刷新只允许发生在 registry 路径的 `valid_access_token_for_server`）。
pub(crate) fn saved_unexpired_access_token_for_server(
    server: &str,
    config: &ConfiguredMcpAuthServer,
) -> Option<String> {
    let server_url = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())?;
    let bundle = load_bundle(server, server_url).ok()?;
    fresh_access_token_from_bundle(bundle, now())
}

fn fresh_access_token_from_bundle(
    bundle: Option<StoredOAuthBundle>,
    now_secs: u64,
) -> Option<String> {
    let bundle = bundle?;
    token_is_fresh(&bundle.token, now_secs).then_some(bundle.token.access_token)
}

/// 与 `valid_access_token_for_server` 共用的过期判断（含 `EXPIRY_SKEW_SECS` 余量）。
fn token_is_fresh(token: &OAuthTokenRecord, now_secs: u64) -> bool {
    token.expires_at_epoch_secs > now_secs.saturating_add(EXPIRY_SKEW_SECS)
}

#[derive(Debug)]
struct BoundCallback {
    listener: TcpListener,
    redirect_uri: String,
    path: String,
}

impl BoundCallback {
    fn bind(config: &ConfiguredMcpAuthServer) -> Result<Self, McpError> {
        let oauth = config.oauth.as_ref();
        let configured_port = oauth.and_then(|oauth| oauth.callback_port).unwrap_or(0);
        let (port, path) = match oauth.and_then(|oauth| oauth.redirect_uri.as_deref()) {
            Some(redirect) => {
                let url = Url::parse(redirect).map_err(|error| McpError::InvalidInput {
                    reason: t_with_params(
                        "cli.mcpOAuthRedirectUriInvalid",
                        &[("error", &error.to_string())],
                    ),
                })?;
                if url.scheme() != "http"
                    || !matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
                {
                    return Err(McpError::InvalidInput {
                        reason: t("cli.mcpOAuthNativeCallbackMustBeLocalhost"),
                    });
                }
                (
                    url.port().unwrap_or(configured_port),
                    callback_path(url.path()),
                )
            }
            None => (configured_port, "/oauth/callback".to_string()),
        };
        let listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).map_err(|error| {
                McpError::Io {
                    context: t("cli.mcpOAuthBindLocalhostCallbackFailed"),
                    description: error.to_string(),
                }
            })?;
        let actual_port = listener
            .local_addr()
            .map_err(|error| McpError::Io {
                context: t("cli.mcpOAuthReadCallbackAddrFailed"),
                description: error.to_string(),
            })?
            .port();
        Ok(Self {
            listener,
            redirect_uri: format!("http://127.0.0.1:{actual_port}{path}"),
            path,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn complete_flow(
    context: &CliContext,
    client: &Client,
    server: &str,
    server_url: &str,
    callback: BoundCallback,
    metadata: OAuthServerMetadata,
    credentials: OAuthClientCredentials,
    verifier: String,
    expected_state: String,
) -> Result<(), CliError> {
    callback
        .listener
        .set_nonblocking(true)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.configureMcpOAuthCallbackFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let started = Instant::now();
    let (code, state) = loop {
        match callback.listener.accept() {
            Ok((mut stream, _)) => match read_callback(&mut stream, &callback.path) {
                Ok(values) => {
                    write_callback(&mut stream, true)?;
                    break values;
                }
                Err(error) => {
                    let _ = write_callback(&mut stream, false);
                    return Err(error);
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if started.elapsed() >= CALLBACK_TIMEOUT {
                    return Err(CliError::Config {
                        reason: t("cli.mcpOAuthCallbackWaitTimeout").to_string(),
                    });
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.receiveMcpOAuthCallbackFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
        }
    };
    if state != expected_state {
        return Err(CliError::Config {
            reason: t("cli.mcpOAuthCallbackStateMismatch").to_string(),
        });
    }
    check_network(context, &metadata.token_endpoint).map_err(mcp_to_cli)?;
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", callback.redirect_uri.clone()),
        ("client_id", credentials.client_id.clone()),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = credentials.client_secret.clone() {
        form.push(("client_secret", secret));
    }
    let response = post_form(
        client,
        "mcp_oauth_token_exchange",
        &metadata.token_endpoint,
        &form,
    )
    .map_err(mcp_to_cli)?;
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.parseMcpOAuthTokenResponseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !status.is_success() {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.mcpOAuthTokenExchangeFailed",
                &[(
                    "error",
                    value
                        .get("error_description")
                        .or_else(|| value.get("error"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown_error"),
                )],
            ),
        });
    }
    let token = parse_token(&value, None).map_err(mcp_to_cli)?;
    save_bundle(
        server,
        server_url,
        &StoredOAuthBundle {
            server_url: server_url.to_string(),
            redirect_uri: callback.redirect_uri,
            metadata,
            client: credentials,
            token,
        },
    )
}

fn read_callback(
    stream: &mut TcpStream,
    expected_path: &str,
) -> Result<(String, String), CliError> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.configureMcpOAuthCallbackReadTimeoutFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let mut request = Vec::new();
    let mut buffer = [0u8; 2048];
    loop {
        let count = stream.read(&mut buffer).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.readMcpOAuthCallbackFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        if count == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..count]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if request.len() > MAX_CALLBACK_BYTES {
            return Err(CliError::Config {
                reason: t("cli.mcpOAuthCallbackRequestTooLarge").to_string(),
            });
        }
    }
    let request = String::from_utf8(request).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.mcpOAuthCallbackNotUtf8",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut line = request
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    if line.next() != Some("GET") {
        return Err(CliError::Config {
            reason: t("cli.mcpOAuthCallbackOnlyAcceptsGet").to_string(),
        });
    }
    let target = line.next().ok_or_else(|| CliError::Config {
        reason: t("cli.mcpOAuthCallbackMissingUrl").to_string(),
    })?;
    let url =
        Url::parse(&format!("http://127.0.0.1{target}")).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.parseMcpOAuthCallbackUrlFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if url.path() != expected_path {
        return Err(CliError::Config {
            reason: t("cli.mcpOAuthCallbackPathMismatch").to_string(),
        });
    }
    let params = url.query_pairs().collect::<BTreeMap<_, _>>();
    if let Some(error) = params.get("error") {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.mcpOAuthProviderDenied",
                &[("error", &error.to_string())],
            ),
        });
    }
    let code = params.get("code").ok_or_else(|| CliError::Config {
        reason: t("cli.mcpOAuthCallbackMissingCode").to_string(),
    })?;
    let state = params.get("state").ok_or_else(|| CliError::Config {
        reason: t("cli.mcpOAuthCallbackMissingState").to_string(),
    })?;
    Ok((code.to_string(), state.to_string()))
}

fn write_callback(stream: &mut TcpStream, success: bool) -> Result<(), CliError> {
    let body = if success {
        "MCP authentication completed. You may close this window."
    } else {
        "MCP authentication failed. Return to PoemAI for details."
    };
    let status = if success { "200 OK" } else { "400 Bad Request" };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.writeMcpOAuthCallbackResponseFailed",
                &[("error", &error.to_string())],
            ),
        })
}

fn resolve_client(
    context: &CliContext,
    client: &Client,
    server: &str,
    config: &ConfiguredMcpAuthServer,
    server_url: &str,
    metadata: &OAuthServerMetadata,
    redirect_uri: &str,
) -> Result<OAuthClientCredentials, McpError> {
    if let Some(oauth) = &config.oauth
        && let Some(client_id) = oauth.client_id.as_deref().map(str::trim)
        && !client_id.is_empty()
    {
        return Ok(OAuthClientCredentials {
            client_id: client_id.to_string(),
            client_secret: oauth
                .client_secret
                .clone()
                .filter(|value| !value.trim().is_empty()),
        });
    }
    if let Some(bundle) = load_bundle(server, server_url).map_err(cli_to_mcp)? {
        return Ok(bundle.client);
    }
    let endpoint =
        metadata
            .registration_endpoint
            .as_deref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("cli.oauthMetadataMissingRegistrationEndpoint"),
            })?;
    check_network(context, endpoint)?;
    let response = post_json(
        client,
        "mcp_oauth_client_registration",
        endpoint,
        &serde_json::json!({
            "client_name": "PoemAI MCP Client",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none"
        }),
    )?;
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|error| McpError::Parse {
            reason: t_with_params(
                "cli.parseOAuthClientRegResponseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !status.is_success() {
        return Err(McpError::InvalidInput {
            reason: t_with_params(
                "cli.oAuthDynamicClientRegFailed",
                &[("value", &value.to_string())],
            ),
        });
    }
    let client_id = value
        .get("client_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| McpError::Parse {
            reason: t("cli.oAuthRegResponseMissingClientId"),
        })?;
    Ok(OAuthClientCredentials {
        client_id: client_id.to_string(),
        client_secret: value
            .get("client_secret")
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string),
    })
}

fn discover_metadata(
    context: &CliContext,
    client: &Client,
    config: &ConfiguredMcpAuthServer,
    server_url: &str,
) -> Result<OAuthServerMetadata, McpError> {
    if let Some(url) = config
        .oauth
        .as_ref()
        .and_then(|oauth| oauth.auth_server_metadata_url.as_deref())
    {
        return fetch_metadata(context, client, url);
    }
    let server = Url::parse(server_url).map_err(|error| McpError::InvalidInput {
        reason: t_with_params("cli.mcpServerUrlInvalid", &[("error", &error.to_string())]),
    })?;
    let origin = server.origin().ascii_serialization();
    let mut resource_urls = Vec::new();
    if server.path() != "/" {
        resource_urls.push(format!(
            "{origin}/.well-known/oauth-protected-resource{}",
            server.path()
        ));
    }
    resource_urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
    let issuer = resource_urls
        .into_iter()
        .find_map(|url| {
            fetch_optional_json(context, client, &url)
                .ok()
                .flatten()
                .and_then(|value| {
                    value
                        .get("authorization_servers")?
                        .as_array()?
                        .first()?
                        .as_str()
                        .map(ToString::to_string)
                })
        })
        .unwrap_or(origin);
    let issuer_url = Url::parse(&issuer).map_err(|error| McpError::InvalidInput {
        reason: t_with_params(
            "cli.oauthIssuerUrlInvalid",
            &[("error", &error.to_string())],
        ),
    })?;
    let issuer_origin = issuer_url.origin().ascii_serialization();
    let path = issuer_url.path().trim_end_matches('/');
    let mut candidates = Vec::new();
    if !path.is_empty() && path != "/" {
        candidates.push(format!(
            "{issuer_origin}/.well-known/oauth-authorization-server{path}"
        ));
        candidates.push(format!(
            "{issuer_origin}/.well-known/openid-configuration{path}"
        ));
    }
    candidates.push(format!(
        "{}/.well-known/oauth-authorization-server",
        issuer.trim_end_matches('/')
    ));
    candidates.push(format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ));
    for candidate in candidates {
        if let Ok(metadata) = fetch_metadata(context, client, &candidate) {
            return Ok(metadata);
        }
    }
    Err(McpError::InvalidInput {
        reason: t("cli.cannotDiscoverMcpOAuthMetadata").to_string(),
    })
}

fn fetch_metadata(
    context: &CliContext,
    client: &Client,
    url: &str,
) -> Result<OAuthServerMetadata, McpError> {
    let value = fetch_json(context, client, "mcp_oauth_metadata", url)?;
    let metadata =
        serde_json::from_value::<OAuthServerMetadata>(value).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "cli.parseMcpOAuthMetadataFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    validate_endpoint(&metadata.authorization_endpoint)?;
    validate_endpoint(&metadata.token_endpoint)?;
    if let Some(endpoint) = &metadata.registration_endpoint {
        validate_endpoint(endpoint)?;
    }
    Ok(metadata)
}

fn fetch_json(
    context: &CliContext,
    client: &Client,
    operation: &str,
    url: &str,
) -> Result<serde_json::Value, McpError> {
    check_network(context, url)?;
    let response = get(client, operation, url)?;
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|error| McpError::Parse {
            reason: t_with_params(
                "cli.parseMcpOAuthDiscoveryResponseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !status.is_success() {
        return Err(McpError::InvalidInput {
            reason: t_with_params(
                "cli.mcpOauthBroker.discoveryHttp",
                &[("status", status.to_string().as_str())],
            ),
        });
    }
    Ok(value)
}

fn fetch_optional_json(
    context: &CliContext,
    client: &Client,
    url: &str,
) -> Result<Option<serde_json::Value>, McpError> {
    check_network(context, url)?;
    let response = get(client, "mcp_oauth_resource_metadata", url)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|error| McpError::Parse {
            reason: t_with_params(
                "cli.parseMcpOAuthResourceMetadataFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !status.is_success() {
        return Err(McpError::InvalidInput {
            reason: t_with_params(
                "cli.mcpOauthBroker.resourceMetadataHttp",
                &[("status", status.to_string().as_str())],
            ),
        });
    }
    Ok(Some(value))
}

fn authorization_url(
    metadata: &OAuthServerMetadata,
    credentials: &OAuthClientCredentials,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
    scopes: &[String],
) -> Result<String, McpError> {
    let mut url =
        Url::parse(&metadata.authorization_endpoint).map_err(|error| McpError::InvalidInput {
            reason: t_with_params(
                "cli.authorizationEndpointInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
    let mut query = url.query_pairs_mut();
    query
        .append_pair("response_type", "code")
        .append_pair("client_id", &credentials.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state);
    if !scopes.is_empty() {
        query.append_pair("scope", &scopes.join(" "));
    }
    drop(query);
    Ok(url.to_string())
}

fn requested_scopes(
    config: &ConfiguredMcpAuthServer,
    metadata: &OAuthServerMetadata,
) -> Vec<String> {
    config
        .oauth
        .as_ref()
        .filter(|oauth| !oauth.scopes.is_empty())
        .map(|oauth| oauth.scopes.clone())
        .unwrap_or_else(|| metadata.scopes_supported.clone())
}

fn parse_token(
    value: &serde_json::Value,
    previous_refresh: Option<String>,
) -> Result<OAuthTokenRecord, McpError> {
    if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
        return Err(McpError::InvalidInput {
            reason: t_with_params("cli.oauthTokenEndpointError", &[("error", error)]),
        });
    }
    let access_token = value
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| McpError::Parse {
            reason: t("cli.oauthTokenResponseMissingAccessToken").to_string(),
        })?;
    Ok(OAuthTokenRecord {
        access_token: access_token.to_string(),
        refresh_token: value
            .get("refresh_token")
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string)
            .or(previous_refresh),
        expires_at_epoch_secs: now().saturating_add(
            value
                .get("expires_in")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(3600),
        ),
    })
}

fn validated_server_url(config: &ConfiguredMcpAuthServer) -> Result<String, McpError> {
    let url = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("cli.mcpOAuthServerMissingUrl").to_string(),
        })?;
    validate_endpoint(url)?;
    Ok(url.to_string())
}

fn validate_endpoint(value: &str) -> Result<(), McpError> {
    let url = Url::parse(value).map_err(|error| McpError::InvalidInput {
        reason: t_with_params("cli.oauthUrlInvalid", &[("error", &error.to_string())]),
    })?;
    let loopback = matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    );
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(McpError::InvalidInput {
            reason: t("cli.oauthEndpointMustUseHttps").to_string(),
        });
    }
    Ok(())
}

fn check_network(context: &CliContext, url: &str) -> Result<(), McpError> {
    validate_endpoint(url)?;
    crate::runtime::model_api_network_guard(context)
        .check_url(url)
        .map_err(|error| McpError::InvalidInput {
            reason: t_with_params(
                "cli.mcpOAuthRequestDeniedByNetworkPolicy",
                &[("error", &error.to_string())],
            ),
        })
}

fn http_client() -> Result<Client, McpError> {
    Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| McpError::Io {
            context: t("cli.createMcpOAuthHttpClientFailed"),
            description: error.to_string(),
        })
}

fn get(client: &Client, operation: &str, url: &str) -> Result<Response, McpError> {
    let result = client.get(url).send();
    audit(operation, url, result.is_ok());
    result.map_err(|error| McpError::Io {
        context: t_with_params("cli.mcpOAuthGetFailed", &[("operation", operation)]),
        description: error.to_string(),
    })
}

fn post_json(
    client: &Client,
    operation: &str,
    url: &str,
    body: &serde_json::Value,
) -> Result<Response, McpError> {
    let result = client.post(url).json(body).send();
    audit(operation, url, result.is_ok());
    result.map_err(|error| McpError::Io {
        context: t_with_params("cli.mcpOAuthPostFailed", &[("operation", operation)]),
        description: error.to_string(),
    })
}

fn post_form(
    client: &Client,
    operation: &str,
    url: &str,
    form: &[(&str, String)],
) -> Result<Response, McpError> {
    let result = client.post(url).form(form).send();
    audit(operation, url, result.is_ok());
    result.map_err(|error| McpError::Io {
        context: t_with_params("cli.mcpOAuthFormPostFailed", &[("operation", operation)]),
        description: error.to_string(),
    })
}

fn audit(operation: &str, url: &str, success: bool) {
    record_outbound_audit(
        OutboundAuditEvent::new(
            OutboundAuditChannel::OAuth,
            operation,
            url,
            if success { "response" } else { "error" },
        )
        .with_transport("https"),
    );
}

fn credential_key(server: &str, server_url: &str) -> String {
    let digest = Sha256::digest(format!("{server}\n{server_url}").as_bytes());
    format!("mcp-oauth-{}", &format!("{digest:x}")[..24])
}

fn load_bundle(server: &str, server_url: &str) -> Result<Option<StoredOAuthBundle>, CliError> {
    let storage = poem_config::secure_storage::SecureStorage::new();
    let Some(json) = storage
        .retrieve_named(&credential_key(server, server_url))
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.readMcpOAuthOsCredentialsFailed",
                &[("error", &error.to_string())],
            ),
        })?
    else {
        return Ok(None);
    };
    let bundle =
        serde_json::from_str::<StoredOAuthBundle>(&json).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.parseMcpOAuthOsCredentialsFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if bundle.server_url != server_url {
        return Err(CliError::Config {
            reason: t("cli.mcpOAuthCredentialsServerUrlMismatch").to_string(),
        });
    }
    Ok(Some(bundle))
}

fn save_bundle(server: &str, server_url: &str, bundle: &StoredOAuthBundle) -> Result<(), CliError> {
    let json = serde_json::to_string(bundle).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.serializeMcpOAuthCredentialsFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    poem_config::secure_storage::SecureStorage::new()
        .store_named(&credential_key(server, server_url), &json)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.saveMcpOAuthOsCredentialsFailed",
                &[("error", &error.to_string())],
            ),
        })
}

fn delete_bundle(server: &str, server_url: &str) -> Result<(), CliError> {
    poem_config::secure_storage::SecureStorage::new()
        .delete_named(&credential_key(server, server_url))
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.deleteMcpOAuthOsCredentialsFailed",
                &[("error", &error.to_string())],
            ),
        })
}

fn callback_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        "/oauth/callback".to_string()
    } else {
        path.to_string()
    }
}

fn random_urlsafe(bytes: usize) -> String {
    let mut value = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut value);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn mcp_to_cli(error: McpError) -> CliError {
    CliError::Config {
        reason: error.to_string(),
    }
}

fn cli_to_mcp(error: CliError) -> McpError {
    McpError::InvalidInput {
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_tools::additional_tools::ConfiguredMcpOAuth;

    #[test]
    fn authorization_url_contains_pkce_and_state() {
        let metadata = OAuthServerMetadata {
            authorization_endpoint: "https://auth.example/authorize".to_string(),
            token_endpoint: "https://auth.example/token".to_string(),
            registration_endpoint: None,
            scopes_supported: Vec::new(),
        };
        let client = OAuthClientCredentials {
            client_id: "client".to_string(),
            client_secret: None,
        };
        let url = authorization_url(
            &metadata,
            &client,
            "http://127.0.0.1:3000/oauth/callback",
            "challenge",
            "state-value",
            &["read".to_string(), "write".to_string()],
        )
        .unwrap();
        let parsed_url = Url::parse(&url).unwrap();
        let params = parsed_url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["state"], "state-value");
        assert_eq!(params["scope"], "read write");
    }

    #[test]
    fn callback_rejects_non_loopback_redirect() {
        let config = ConfiguredMcpAuthServer::http("https://mcp.example/mcp").with_oauth(
            ConfiguredMcpOAuth {
                redirect_uri: Some("https://public.example/callback".to_string()),
                ..Default::default()
            },
        );
        assert!(
            BoundCallback::bind(&config)
                .unwrap_err()
                .to_string()
                .contains("localhost")
        );
    }

    fn bundle_with_token(token: OAuthTokenRecord) -> StoredOAuthBundle {
        StoredOAuthBundle {
            server_url: "https://mcp.example/mcp".to_string(),
            redirect_uri: "http://127.0.0.1:3000/oauth/callback".to_string(),
            metadata: OAuthServerMetadata {
                authorization_endpoint: "https://auth.example/authorize".to_string(),
                token_endpoint: "https://auth.example/token".to_string(),
                registration_endpoint: None,
                scopes_supported: Vec::new(),
            },
            client: OAuthClientCredentials {
                client_id: "client".to_string(),
                client_secret: None,
            },
            token,
        }
    }

    #[test]
    fn startup_unexpired_bundle_yields_access_token() {
        let bundle = bundle_with_token(OAuthTokenRecord {
            access_token: "fresh-token".to_string(),
            refresh_token: Some("refresh".to_string()),
            expires_at_epoch_secs: 10_000,
        });
        assert_eq!(
            fresh_access_token_from_bundle(Some(bundle), 1_000).as_deref(),
            Some("fresh-token")
        );
    }

    #[test]
    fn startup_expired_bundle_with_refresh_token_yields_none_without_refresh() {
        // 纯函数：不发起网络请求、不写盘、不删除；过期即 None，refresh_token 被忽略。
        let bundle = bundle_with_token(OAuthTokenRecord {
            access_token: "stale-token".to_string(),
            refresh_token: Some("refresh".to_string()),
            expires_at_epoch_secs: 1_000,
        });
        assert_eq!(fresh_access_token_from_bundle(Some(bundle), 5_000), None);
    }

    #[test]
    fn startup_token_inside_skew_window_is_treated_as_expired() {
        let expires = 2_000;
        let bundle = bundle_with_token(OAuthTokenRecord {
            access_token: "edge-token".to_string(),
            refresh_token: None,
            expires_at_epoch_secs: expires,
        });
        // now + EXPIRY_SKEW_SECS == expires 时不再视为有效（与 valid_access_token_for_server 一致）。
        assert_eq!(
            fresh_access_token_from_bundle(Some(bundle.clone()), expires - EXPIRY_SKEW_SECS),
            None
        );
        assert_eq!(
            fresh_access_token_from_bundle(Some(bundle), expires - EXPIRY_SKEW_SECS - 1).as_deref(),
            Some("edge-token")
        );
    }

    #[test]
    fn startup_missing_bundle_yields_none() {
        assert_eq!(fresh_access_token_from_bundle(None, 1_000), None);
    }

    #[test]
    fn startup_lookup_without_url_yields_none() {
        let config = ConfiguredMcpAuthServer::http("   ");
        assert_eq!(
            saved_unexpired_access_token_for_server("linear", &config),
            None
        );
    }

    #[test]
    fn refresh_token_is_preserved_when_not_rotated() {
        let token = parse_token(
            &serde_json::json!({"access_token":"next","expires_in":600}),
            Some("refresh".to_string()),
        )
        .unwrap();
        assert_eq!(token.refresh_token.as_deref(), Some("refresh"));
    }
}
