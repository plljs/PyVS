//! 云 provider 认证与签名工具。
//!
//! 本模块实现无需外部云 SDK 的真实认证边界：AWS SigV4、AWS 环境/共享凭据链、
//! Azure bearer/api-key header 和 Google bearer header。无法解析凭据时返回明确错误，
//! 不会静默构造不完整的认证请求。

use chrono::{DateTime, Utc};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use poem_i18n::{t, t_with_params};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// AWS URI 编码保留字符集合。
///
/// SigV4 canonical URI/query 要求空格等字符按 RFC3986 编码，且 `~` 保持未编码。
const AWS_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'/')
    .add(b':')
    .add(b'<')
    .add(b'>')
    .add(b'=')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// AWS Bedrock runtime 服务名。
const AWS_BEDROCK_SERVICE: &str = "bedrock";

/// AWS SigV4 凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsCredentials {
    /// AWS access key ID，用于标识签名主体。
    pub access_key_id: String,
    /// AWS secret access key，只用于本地计算签名，不应写入日志。
    pub secret_access_key: String,
    /// 可选 session token。
    pub session_token: Option<String>,
}

/// AWS 凭据来源审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsCredentialStatus {
    /// 是否已找到可用于 SigV4 的静态凭据。
    pub configured: bool,
    /// 凭据来源：`api_key`、`env`、`shared_file` 或 `missing`。
    pub source: &'static str,
    /// AWS profile 名称。
    pub profile: Option<String>,
    /// 共享 credentials 文件路径。
    pub shared_credentials_path: Option<PathBuf>,
}

/// Azure Identity/Entra 环境配置审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzureIdentityStatus {
    /// 是否配置了可用于 client credentials flow 的环境变量。
    pub client_credentials_configured: bool,
    /// 是否已有 bearer token 或 api-key 可走 OpenAI-compatible HTTP。
    pub bearer_or_key_configured: bool,
}

/// Google Application Default Credentials / service account 审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleAuthStatus {
    /// 是否已有 bearer token 或 api-key 可走 OpenAI-compatible HTTP。
    pub bearer_or_key_configured: bool,
    /// 是否设置 GOOGLE_APPLICATION_CREDENTIALS。
    pub application_credentials_configured: bool,
    /// service account JSON 是否包含 token_uri/client_email/private_key。
    pub service_account_json_valid: bool,
    /// service account client_email。
    pub service_account_email: Option<String>,
    /// 凭据文件路径。
    pub credentials_path: Option<PathBuf>,
}

impl AwsCredentials {
    /// 判断凭据是否包含必需字段。
    ///
    /// 返回值为 `true` 表示 access key 和 secret key 都非空。
    pub fn is_complete(&self) -> bool {
        !self.access_key_id.trim().is_empty() && !self.secret_access_key.trim().is_empty()
    }
}

/// 审计 AWS Bedrock 静态凭据来源。
pub fn aws_credential_status(config_api_key: Option<&str>) -> AwsCredentialStatus {
    // 按优先级选择显式配置、进程环境和共享 credentials 文件，并返回可审计来源。
    if let Some(api_key) = config_api_key
        && let Some((access_key_id, secret_access_key)) = api_key.split_once(':')
        && !access_key_id.trim().is_empty()
        && !secret_access_key.trim().is_empty()
    {
        return AwsCredentialStatus {
            configured: true,
            source: "api_key",
            profile: None,
            shared_credentials_path: None,
        };
    }
    if aws_credentials_from_env().is_some() {
        return AwsCredentialStatus {
            configured: true,
            source: "env",
            profile: None,
            shared_credentials_path: None,
        };
    }
    let profile = aws_profile_from_env();
    // 共享文件不存在时视为未配置；读取失败则保留路径，供上层诊断权限或格式问题。
    if let Some(path) = aws_shared_credentials_path_from_env() {
        if aws_credentials_from_shared_file(&path, &profile)
            .ok()
            .flatten()
            .is_some()
        {
            return AwsCredentialStatus {
                configured: true,
                source: "shared_file",
                profile: Some(profile),
                shared_credentials_path: Some(path),
            };
        }
        return AwsCredentialStatus {
            configured: false,
            source: "missing",
            profile: Some(profile),
            shared_credentials_path: Some(path),
        };
    }
    AwsCredentialStatus {
        configured: false,
        source: "missing",
        profile: Some(profile),
        shared_credentials_path: None,
    }
}

/// AWS SigV4 签名输入。
#[derive(Debug, Clone)]
pub struct AwsSigV4Request<'a> {
    /// HTTP method。
    pub method: &'a str,
    /// 请求 URL。
    pub url: &'a str,
    /// AWS 区域。
    pub region: &'a str,
    /// AWS 服务名。
    pub service: &'a str,
    /// 请求体字节。
    pub body: &'a [u8],
    /// 已有请求头。
    pub headers: HeaderMap,
    /// 签名时间。
    pub now: DateTime<Utc>,
}

/// AWS SigV4 签名结果。
#[derive(Debug, Clone)]
pub struct AwsSigV4SignedRequest {
    /// 签名后的请求头。
    pub headers: HeaderMap,
    /// Canonical request，测试和审计使用。
    pub canonical_request: String,
    /// String-to-sign，测试和审计使用。
    pub string_to_sign: String,
}

/// 从环境变量解析 AWS 凭据。
///
/// `get` 是环境读取函数，测试可注入固定 map。支持标准 `AWS_ACCESS_KEY_ID`、
/// `AWS_SECRET_ACCESS_KEY`、`AWS_SESSION_TOKEN`。
pub fn aws_credentials_from_env_with<F>(get: F) -> Option<AwsCredentials>
where
    F: Fn(&str) -> Option<String>,
{
    let access_key_id = get("AWS_ACCESS_KEY_ID")
        .or_else(|| get("AWS_ACCESS_KEY"))
        .filter(|value| !value.trim().is_empty())?;
    let secret_access_key = get("AWS_SECRET_ACCESS_KEY")
        .or_else(|| get("AWS_SECRET_KEY"))
        .filter(|value| !value.trim().is_empty())?;
    let session_token = get("AWS_SESSION_TOKEN").filter(|value| !value.trim().is_empty());
    Some(AwsCredentials {
        access_key_id,
        secret_access_key,
        session_token,
    })
}

/// 从当前进程环境解析 AWS 凭据。
pub fn aws_credentials_from_env() -> Option<AwsCredentials> {
    aws_credentials_from_env_with(|key| std::env::var(key).ok())
}

/// 从 AWS 共享 credentials 文件解析指定 profile。
///
/// `path` 是 credentials 文件路径；`profile` 是 section 名称。该函数只解析
/// `aws_access_key_id`、`aws_secret_access_key` 和 `aws_session_token`。
pub fn aws_credentials_from_shared_file(
    path: &Path,
    profile: &str,
) -> Result<Option<AwsCredentials>, String> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(t_with_params(
                "cloudAuth.readAwsCredentialsFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ));
        }
    };
    Ok(parse_aws_credentials_profile(&source, profile))
}

/// 按旧 AWS CLI 共享凭据规则解析 profile。
pub fn parse_aws_credentials_profile(source: &str, profile: &str) -> Option<AwsCredentials> {
    let mut current_section = String::new();
    let mut values = BTreeMap::<String, String>::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if current_section != profile {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    let credentials = AwsCredentials {
        access_key_id: values.get("aws_access_key_id")?.clone(),
        secret_access_key: values.get("aws_secret_access_key")?.clone(),
        session_token: values.get("aws_session_token").cloned(),
    };
    credentials.is_complete().then_some(credentials)
}

/// 解析 AWS 默认 profile 名称。
pub fn aws_profile_from_env() -> String {
    std::env::var("AWS_PROFILE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// 解析 AWS 共享 credentials 文件路径。
pub fn aws_shared_credentials_path_from_env() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AWS_SHARED_CREDENTIALS_FILE")
        && !path.trim().is_empty()
    {
        return Some(PathBuf::from(path));
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()?;
    Some(PathBuf::from(home).join(".aws").join("credentials"))
}

/// 解析 AWS 区域。
pub fn aws_region_from_env_or_base_url(base_url: &str) -> Option<String> {
    if let Ok(region) = std::env::var("AWS_REGION")
        && !region.trim().is_empty()
    {
        return Some(region);
    }
    if let Ok(region) = std::env::var("AWS_DEFAULT_REGION")
        && !region.trim().is_empty()
    {
        return Some(region);
    }
    parse_bedrock_region_from_url(base_url)
}

/// 从 Bedrock endpoint host 中解析 region。
pub fn parse_bedrock_region_from_url(base_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(base_url).ok()?;
    let host = url.host_str()?;
    let marker = ".bedrock-runtime.";
    if let Some(rest) = host.strip_prefix("bedrock-runtime.") {
        return rest.split('.').next().map(str::to_string);
    }
    let start = host.find(marker)? + marker.len();
    host[start..].split('.').next().map(str::to_string)
}

/// 构造 Bedrock runtime InvokeModel endpoint。
///
/// `base_url` 是 Bedrock runtime base endpoint；`model` 是模型 id。返回值使用
/// URL percent encoding 处理模型 id 中的 `/`、`:` 等字符。
pub fn bedrock_invoke_model_endpoint(base_url: &str, model: &str) -> String {
    let normalized = base_url.trim().trim_end_matches('/');
    let encoded_model = aws_uri_encode(model);
    format!("{normalized}/model/{encoded_model}/invoke")
}

/// 构造 Bedrock Runtime InvokeModelWithResponseStream endpoint（对齐 AWS SDK）。
pub fn bedrock_invoke_model_with_response_stream_endpoint(base_url: &str, model: &str) -> String {
    let normalized = base_url.trim().trim_end_matches('/');
    let encoded_model = aws_uri_encode(model);
    format!("{normalized}/model/{encoded_model}/invoke-with-response-stream")
}

/// 用于访问 Vertex / Cloud Platform API 的 Google OAuth 作用域。
pub const GOOGLE_CLOUD_PLATFORM_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

/// 从 service account JSON 签发 JWT 并换取 access token（对齐 google-auth-library）。
///
/// 无有效 ADC 或私钥无法签名时返回 `Err`，不伪造 token。
pub fn fetch_google_access_token_from_adc(
    http: &reqwest::blocking::Client,
) -> Result<String, String> {
    let path = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS")
        .map(PathBuf::from)
        .ok_or_else(|| t("api.vertexAdcCredentialsNotSet"))?;
    let source = fs::read_to_string(&path).map_err(|error| {
        t_with_params(
            "cloudAuth.readGoogleCredentialsFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    fetch_google_access_token_from_service_account_json(http, &source)
}

/// 从 service account JSON 字符串换取 access token。
pub fn fetch_google_access_token_from_service_account_json(
    http: &reqwest::blocking::Client,
    source: &str,
) -> Result<String, String> {
    let value: Value = serde_json::from_str(source).map_err(|error| {
        t_with_params(
            "cloudAuth.googleServiceAccountInvalidJson",
            &[("error", &error.to_string())],
        )
    })?;
    let client_email = value
        .get("client_email")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| t("api.googleServiceAccountMissingClientEmail"))?;
    let private_key = value
        .get("private_key")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| t("api.googleServiceAccountMissingPrivateKey"))?;
    let token_uri = value
        .get("token_uri")
        .and_then(Value::as_str)
        .unwrap_or("https://oauth2.googleapis.com/token");
    // token_uri 经过固定 Google OAuth 端点校验，禁止 service account JSON 将 token 交换重定向到任意主机。
    validate_google_token_uri(token_uri)?;
    let now = Utc::now().timestamp();
    let claims = serde_json::json!({
        "iss": client_email,
        "sub": client_email,
        "aud": token_uri,
        "iat": now,
        "exp": now + 3600,
        "scope": GOOGLE_CLOUD_PLATFORM_SCOPE,
    });
    let jwt = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
        &claims,
        &jsonwebtoken::EncodingKey::from_rsa_pem(private_key.as_bytes()).map_err(|error| {
            t_with_params(
                "cloudAuth.googlePrivateKeyParseFailed",
                &[("error", &error.to_string())],
            )
        })?,
    )
    .map_err(|error| {
        t_with_params(
            "cloudAuth.googleJwtSignFailed",
            &[("error", &error.to_string())],
        )
    })?;

    #[derive(serde::Deserialize)]
    struct TokenResponse {
        access_token: String,
    }
    let response = http
        .post(token_uri)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!(
            "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion={jwt}"
        ))
        .send()
        .map_err(|error| {
            t_with_params(
                "cloudAuth.googleTokenRequestFailed",
                &[("error", &error.to_string())],
            )
        })?;
    if !response.status().is_success() {
        let body = response.text().unwrap_or_default();
        return Err(t_with_params(
            "cloudAuth.googleTokenEndpointError",
            &[("body", &body)],
        ));
    }
    let parsed: TokenResponse = response.json().map_err(|error| {
        t_with_params(
            "cloudAuth.googleTokenResponseParseFailed",
            &[("error", &error.to_string())],
        )
    })?;
    if parsed.access_token.trim().is_empty() {
        return Err(t("cloudAuth.googleTokenResponseMissingAccessToken"));
    }
    Ok(parsed.access_token)
}

fn validate_google_token_uri(token_uri: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(token_uri).map_err(|error| {
        t_with_params(
            "cloudAuth.googleTokenUriInvalid",
            &[("error", &error.to_string())],
        )
    })?;
    // 只接受 HTTPS、固定主机和精确 /token 路径，且拒绝用户信息、查询串和 fragment。
    let allowed = parsed.scheme() == "https"
        && parsed.host_str() == Some("oauth2.googleapis.com")
        && parsed.port_or_known_default() == Some(443)
        && parsed.path() == "/token"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none();
    if !allowed {
        return Err(t("cloudAuth.googleTokenUriMustBeHttps"));
    }
    Ok(())
}

/// 解析 AWS event stream binary frame，提取 `:message-type` event 的 payload。
///
/// Bedrock InvokeModelWithResponseStream 返回 application/vnd.amazon.eventstream 帧；
/// 每帧 payload 常为 `{"bytes":"<base64 anthropic chunk>"}` 或直接 Anthropic SSE JSON 字符串。
pub fn decode_bedrock_event_stream_chunk(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 16 {
        return None;
    }
    // event stream 头部包含总长度和 header 长度；仅截取 payload，不在此处解释校验 CRC。
    let total_length = u32::from_be_bytes(raw[0..4].try_into().ok()?) as usize;
    if total_length < 16 || total_length > raw.len() {
        return None;
    }
    let headers_length = u32::from_be_bytes(raw[4..8].try_into().ok()?) as usize;
    let headers_end = 12usize.saturating_add(headers_length);
    if headers_end > total_length {
        return None;
    }
    let payload_end = total_length.saturating_sub(4);
    if payload_end <= headers_end || payload_end > raw.len() {
        return None;
    }
    let payload = &raw[headers_end..payload_end];
    Some(payload.to_vec())
}

/// 从 Bedrock 流式 payload JSON 提取 Anthropic 兼容 SSE `data:` 行文本。
pub fn bedrock_stream_payload_to_sse_data_line(payload: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    // Bedrock payload 可能是 bytes base64 包装，也可能已是 Anthropic JSON；两者统一为 data 行。
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(b64) = value.get("bytes").and_then(Value::as_str) {
            use base64::Engine;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok()?;
            let inner = String::from_utf8(decoded).ok()?;
            return Some(format!("data: {inner}"));
        }
        if value.get("type").is_some() {
            return Some(format!("data: {text}"));
        }
    }
    Some(format!("data: {text}"))
}

/// 对请求执行 AWS SigV4 签名。
pub fn sign_aws_sigv4(
    request: AwsSigV4Request<'_>,
    credentials: &AwsCredentials,
) -> Result<AwsSigV4SignedRequest, String> {
    if !credentials.is_complete() {
        return Err(t("cloudAuth.awsCredentialsIncomplete"));
    }
    let url = reqwest::Url::parse(request.url).map_err(|error| {
        t_with_params(
            "cloudAuth.awsSigV4UrlParseFailed",
            &[("error", &error.to_string())],
        )
    })?;
    let host = url
        .host_str()
        .ok_or_else(|| t("api.awsSigV4UrlMissingHost"))?;
    let amz_date = request.now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_scope = request.now.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(request.body);

    // 先补齐 SigV4 必需头，再按规范组装 canonical request 和 string-to-sign。
    let mut headers = request.headers;
    insert_header(&mut headers, "host", host)?;
    insert_header(&mut headers, "x-amz-date", &amz_date)?;
    insert_header(&mut headers, "x-amz-content-sha256", &payload_hash)?;
    if let Some(token) = credentials.session_token.as_deref() {
        insert_header(&mut headers, "x-amz-security-token", token)?;
    }

    let canonical_uri = canonical_uri(url.path());
    let canonical_query = canonical_query(&url);
    // canonical headers 需要稳定排序；签名头列表必须与 canonical headers 使用同一组字段。
    let (canonical_headers, signed_headers) = canonical_headers(&headers);
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        request.method.to_ascii_uppercase(),
        canonical_uri,
        canonical_query,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let credential_scope = format!(
        "{}/{}/{}/aws4_request",
        date_scope, request.region, request.service
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        amz_date,
        credential_scope,
        sha256_hex(canonical_request.as_bytes())
    );
    let signing_key = aws_signing_key(
        &credentials.secret_access_key,
        &date_scope,
        request.region,
        request.service,
    );
    let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        credentials.access_key_id, credential_scope, signed_headers, signature
    );
    insert_header(&mut headers, "authorization", &authorization)?;

    Ok(AwsSigV4SignedRequest {
        headers,
        canonical_request,
        string_to_sign,
    })
}

/// 使用 Bedrock 服务名执行 SigV4 签名。
pub fn sign_bedrock_request(
    url: &str,
    region: &str,
    body: &[u8],
    headers: HeaderMap,
    credentials: &AwsCredentials,
    now: DateTime<Utc>,
) -> Result<AwsSigV4SignedRequest, String> {
    sign_aws_sigv4(
        AwsSigV4Request {
            method: "POST",
            url,
            region,
            service: AWS_BEDROCK_SERVICE,
            body,
            headers,
            now,
        },
        credentials,
    )
}

/// 从配置或环境变量读取 Azure bearer token。
pub fn azure_bearer_token(config_api_key: &str) -> Option<String> {
    token_from_prefixed_key(config_api_key, "bearer:")
        .or_else(|| env_non_empty("AZURE_OPENAI_ACCESS_TOKEN"))
        .or_else(|| env_non_empty("AZURE_AI_ACCESS_TOKEN"))
}

/// 从配置或环境变量读取 Google bearer token。
pub fn google_bearer_token(config_api_key: &str) -> Option<String> {
    token_from_prefixed_key(config_api_key, "bearer:")
        .or_else(|| env_non_empty("GOOGLE_OAUTH_ACCESS_TOKEN"))
        .or_else(|| env_non_empty("GOOGLE_ACCESS_TOKEN"))
        .or_else(|| env_non_empty("VERTEX_ACCESS_TOKEN"))
}

// ---------------------------------------------------------------------------
// Token 缓存 — Azure Entra ID / Google ADC 均使用此缓存避免每次请求获取
// ---------------------------------------------------------------------------

/// 缓存的 OAuth2 token 及其过期时间。
#[derive(Debug, Clone)]
struct CachedToken {
    token: String,
    expires_at: Instant,
}

/// 全局 token 缓存（按 provider 标识 key 索引）。
static TOKEN_CACHE: OnceLock<Mutex<HashMap<String, CachedToken>>> = OnceLock::new();

fn token_cache() -> &'static Mutex<HashMap<String, CachedToken>> {
    TOKEN_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 从缓存读取未过期的 token。
fn get_cached_token(key: &str) -> Option<String> {
    let cache = token_cache().lock().ok()?;
    cache.get(key).and_then(|cached| {
        if cached.expires_at > Instant::now() {
            Some(cached.token.clone())
        } else {
            None
        }
    })
}

/// 将 token 写入缓存，`ttl_seconds` 为有效时长（秒）。
fn set_cached_token(key: &str, token: String, ttl_seconds: u64) {
    if let Ok(mut cache) = token_cache().lock() {
        cache.insert(
            key.to_string(),
            CachedToken {
                token,
                expires_at: Instant::now() + Duration::from_secs(ttl_seconds),
            },
        );
    }
}

/// 清除指定 key 的缓存 token（用于测试）。
pub fn clear_token_cache(key: &str) {
    if let Ok(mut cache) = token_cache().lock() {
        cache.remove(key);
    }
}

// ---------------------------------------------------------------------------
// Azure Entra ID OAuth2 客户端凭据流程
// ---------------------------------------------------------------------------

/// Azure Entra ID token 端点请求的 scope。
const AZURE_ENTRA_TOKEN_SCOPE: &str = "https://cognitiveservices.azure.com/.default";

/// 使用 Entra ID client-credentials flow 获取 Azure access token。
///
/// 从 `AZURE_CLIENT_ID`、`AZURE_TENANT_ID`、`AZURE_CLIENT_SECRET` 环境变量
/// 读取凭据，POST 到 Entra ID token 端点换取 access_token。
/// 成功获取后自动缓存，默认 TTL 为 `expires_in - 300`（5 分钟安全余量）。
pub fn fetch_azure_access_token_from_entra(
    http: &reqwest::blocking::Client,
) -> Result<String, String> {
    // 检查缓存
    if let Some(token) = get_cached_token("azure_entra") {
        return Ok(token);
    }

    let client_id =
        env_non_empty("AZURE_CLIENT_ID").ok_or_else(|| t("cloudAuth.azureClientIdNotSet"))?;
    let tenant_id =
        env_non_empty("AZURE_TENANT_ID").ok_or_else(|| t("cloudAuth.azureTenantIdNotSet"))?;
    let client_secret = env_non_empty("AZURE_CLIENT_SECRET")
        .ok_or_else(|| t("cloudAuth.azureClientSecretNotSet"))?;

    let token_url = format!(
        "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
        tenant_id
    );

    let params = [
        ("grant_type", "client_credentials"),
        ("client_id", &client_id),
        ("client_secret", &client_secret),
        ("scope", AZURE_ENTRA_TOKEN_SCOPE),
    ];

    let response = http
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .form(&params)
        .send()
        .map_err(|error| {
            t_with_params(
                "cloudAuth.azureTokenRequestFailed",
                &[("error", &error.to_string())],
            )
        })?;

    if !response.status().is_success() {
        let body = response.text().unwrap_or_default();
        return Err(t_with_params(
            "cloudAuth.azureTokenEndpointError",
            &[("body", &body)],
        ));
    }

    #[derive(serde::Deserialize)]
    struct AzureTokenResponse {
        access_token: String,
        expires_in: Option<u64>,
    }

    let parsed: AzureTokenResponse = response.json().map_err(|error| {
        t_with_params(
            "cloudAuth.azureTokenResponseParseFailed",
            &[("error", &error.to_string())],
        )
    })?;

    if parsed.access_token.trim().is_empty() {
        return Err(t("cloudAuth.azureTokenResponseMissingAccessToken"));
    }

    // 缓存：5 分钟安全余量
    let ttl = parsed.expires_in.unwrap_or(3600).saturating_sub(300);
    let token = parsed.access_token;
    set_cached_token("azure_entra", token.clone(), ttl);

    Ok(token)
}

/// 获取 Azure bearer token：先静态查找，再尝试 Entra ID OAuth2。
///
/// 优先级：
/// 1. 配置中的 `bearer:` 前缀或环境变量 `AZURE_OPENAI_ACCESS_TOKEN`
/// 2. Entra ID client-credentials flow（需要 `AZURE_CLIENT_ID` + `AZURE_TENANT_ID` + `AZURE_CLIENT_SECRET`）
pub fn azure_bearer_token_or_fetch(
    config_api_key: &str,
    http: &reqwest::blocking::Client,
) -> Option<String> {
    // 优先静态查找
    if let Some(token) = azure_bearer_token(config_api_key) {
        return Some(token);
    }
    // 尝试 Entra ID client-credentials
    match fetch_azure_access_token_from_entra(http) {
        Ok(token) => Some(token),
        Err(error) => {
            tracing::debug!(
                "{}",
                t_with_params("api.azureEntraIdTokenFetchFailed", &[("error", &error)])
            );
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Google ADC — wire 现有函数到 provider 请求流
// ---------------------------------------------------------------------------

/// 获取 Google bearer token：先静态查找，再尝试 ADC/service account。
///
/// 优先级：
/// 1. 配置中的 `bearer:` 前缀或环境变量 `GOOGLE_OAUTH_ACCESS_TOKEN` / `VERTEX_ACCESS_TOKEN`
/// 2. ADC/service account JWT flow（需要 `GOOGLE_APPLICATION_CREDENTIALS`）
pub fn google_bearer_token_or_fetch(
    config_api_key: &str,
    http: &reqwest::blocking::Client,
) -> Option<String> {
    // 优先静态查找
    if let Some(token) = google_bearer_token(config_api_key) {
        return Some(token);
    }
    // 检查缓存
    if let Some(token) = get_cached_token("google_adc") {
        return Some(token);
    }
    // 尝试 ADC/service account JWT flow
    match fetch_google_access_token_from_adc(http) {
        Ok(token) => {
            // 缓存 55 分钟（Google token 通常 1 小时有效）
            set_cached_token("google_adc", token.clone(), 3300);
            Some(token)
        }
        Err(error) => {
            tracing::debug!(
                "{}",
                t_with_params("api.googleAdcTokenFetchFailed", &[("error", &error)])
            );
            None
        }
    }
}

/// 审计 Azure Identity/Entra 环境配置。
pub fn azure_identity_status(config_api_key: &str) -> AzureIdentityStatus {
    let client_credentials_configured = env_non_empty("AZURE_CLIENT_ID").is_some()
        && env_non_empty("AZURE_TENANT_ID").is_some()
        && env_non_empty("AZURE_CLIENT_SECRET").is_some();
    AzureIdentityStatus {
        client_credentials_configured,
        bearer_or_key_configured: !config_api_key.trim().is_empty()
            || azure_bearer_token(config_api_key).is_some(),
    }
}

/// 审计 Google bearer/API key 与 service account JSON 配置。
pub fn google_auth_status(config_api_key: &str) -> GoogleAuthStatus {
    let credentials_path = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").map(PathBuf::from);
    let (service_account_json_valid, service_account_email) = credentials_path
        .as_deref()
        .and_then(parse_google_service_account_file)
        .map(|parsed| (parsed.valid, parsed.client_email))
        .unwrap_or((false, None));
    GoogleAuthStatus {
        bearer_or_key_configured: !config_api_key.trim().is_empty()
            || google_bearer_token(config_api_key).is_some(),
        application_credentials_configured: credentials_path.is_some(),
        service_account_json_valid,
        service_account_email,
        credentials_path,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedGoogleServiceAccount {
    valid: bool,
    client_email: Option<String>,
}

fn parse_google_service_account_file(path: &Path) -> Option<ParsedGoogleServiceAccount> {
    let source = fs::read_to_string(path).ok()?;
    Some(parse_google_service_account_json(&source))
}

fn parse_google_service_account_json(source: &str) -> ParsedGoogleServiceAccount {
    let value = serde_json::from_str::<Value>(source).unwrap_or(Value::Null);
    let client_email = value
        .get("client_email")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string);
    let private_key_present = value
        .get("private_key")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    let token_uri_present = value
        .get("token_uri")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    let type_ok = value
        .get("type")
        .and_then(Value::as_str)
        .is_none_or(|value| value == "service_account");
    ParsedGoogleServiceAccount {
        valid: type_ok && client_email.is_some() && private_key_present && token_uri_present,
        client_email,
    }
}

/// 插入 bearer authorization header。
pub fn insert_bearer_header(headers: &mut HeaderMap, token: &str) -> Result<(), String> {
    insert_header(headers, "authorization", &format!("Bearer {token}"))
}

/// 插入普通 header。
pub fn insert_header(headers: &mut HeaderMap, name: &str, value: &str) -> Result<(), String> {
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
        t_with_params(
            "cloudAuth.invalidHeaderName",
            &[("name", &name.to_string()), ("error", &error.to_string())],
        )
    })?;
    let value = HeaderValue::from_str(value).map_err(|error| {
        t_with_params(
            "cloudAuth.invalidHeaderValue",
            &[("name", &name.as_str()), ("error", &error.to_string())],
        )
    })?;
    headers.insert(name, value);
    Ok(())
}

/// 生成 SHA256 hex。
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

/// 生成 HMAC-SHA256。
///
/// 使用手写 HMAC 避免新增 hmac crate；块大小 64 字节适用于 SHA256。
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut outer = [0x5c_u8; 64];
    let mut inner = [0x36_u8; 64];
    for index in 0..64 {
        outer[index] ^= key_block[index];
        inner[index] ^= key_block[index];
    }
    let mut inner_hasher = Sha256::new();
    inner_hasher.update(inner);
    inner_hasher.update(data);
    let inner_digest = inner_hasher.finalize();

    let mut outer_hasher = Sha256::new();
    outer_hasher.update(outer);
    outer_hasher.update(inner_digest);
    outer_hasher.finalize().into()
}

/// 生成 AWS signing key。
fn aws_signing_key(secret: &str, date: &str, region: &str, service: &str) -> [u8; 32] {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}

/// 生成 canonical URI。
fn canonical_uri(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        path.split('/')
            .map(aws_uri_encode)
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// 生成 canonical query string。
fn canonical_query(url: &reqwest::Url) -> String {
    let mut pairs = url
        .query_pairs()
        .map(|(key, value)| (aws_uri_encode(&key), aws_uri_encode(&value)))
        .collect::<Vec<_>>();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// 生成 canonical headers 和 signed headers。
fn canonical_headers(headers: &HeaderMap) -> (String, String) {
    let mut pairs = headers
        .iter()
        .filter_map(|(name, value)| {
            value.to_str().ok().map(|value| {
                (
                    name.as_str().to_ascii_lowercase(),
                    normalize_header_value(value),
                )
            })
        })
        .collect::<Vec<_>>();
    pairs.sort_by(|left, right| left.0.cmp(&right.0));
    let canonical = pairs
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect::<String>();
    let signed = pairs
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    (canonical, signed)
}

/// 规范化 header 值中的连续空白。
fn normalize_header_value(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// AWS URI encode。
fn aws_uri_encode(value: &str) -> String {
    utf8_percent_encode(value, AWS_ENCODE_SET).to_string()
}

/// 把字节转小写 hex。
fn hex_lower(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

/// 从 `bearer:<token>` 配置值中提取 token。
fn token_from_prefixed_key(value: &str, prefix: &str) -> Option<String> {
    value
        .trim()
        .strip_prefix(prefix)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

/// 读取非空环境变量。
fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::{Mutex, OnceLock};

    struct EnvVarGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvVarGuard {
        fn clear(keys: &[&'static str]) -> Self {
            let saved = keys
                .iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for key in keys {
                unsafe {
                    std::env::remove_var(key);
                }
            }
            Self { saved }
        }

        fn set_many(values: &[(&'static str, &str)]) -> Self {
            let saved = values
                .iter()
                .map(|(key, _)| (*key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for (key, value) in values {
                unsafe {
                    std::env::set_var(key, value);
                }
            }
            Self { saved }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (key, value) in self.saved.iter_mut().rev() {
                unsafe {
                    if let Some(value) = value.take() {
                        std::env::set_var(key, value);
                    } else {
                        std::env::remove_var(key);
                    }
                }
            }
        }
    }

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// 校验 AWS 共享 credentials profile 解析。
    #[test]
    fn parses_aws_shared_credentials_profile() {
        let credentials = parse_aws_credentials_profile(
            r#"
            [default]
            aws_access_key_id = AKID
            aws_secret_access_key = SECRET
            aws_session_token = TOKEN

            [other]
            aws_access_key_id = OTHER
            "#,
            "default",
        )
        .unwrap();
        assert_eq!(credentials.access_key_id, "AKID");
        assert_eq!(credentials.secret_access_key, "SECRET");
        assert_eq!(credentials.session_token.as_deref(), Some("TOKEN"));
    }

    /// 校验 Bedrock endpoint 解析 region。
    #[test]
    fn parses_bedrock_region_from_endpoint() {
        assert_eq!(
            parse_bedrock_region_from_url("https://bedrock-runtime.us-east-1.amazonaws.com"),
            Some("us-east-1".to_string())
        );
        assert_eq!(
            parse_bedrock_region_from_url(
                "https://vpce-1.bedrock-runtime.eu-west-1.vpce.amazonaws.com"
            ),
            Some("eu-west-1".to_string())
        );
    }

    /// 校验 Bedrock invoke endpoint 会编码模型 id。
    #[test]
    fn bedrock_endpoint_encodes_model_id() {
        let endpoint = bedrock_invoke_model_endpoint(
            "https://bedrock-runtime.us-east-1.amazonaws.com",
            "anthropic.claude-3/sonnet:1",
        );
        assert!(endpoint.ends_with("/model/anthropic.claude-3%2Fsonnet%3A1/invoke"));
    }

    /// 校验 HMAC-SHA256 使用 RFC 4231 测试向量。
    #[test]
    fn hmac_sha256_matches_rfc_vector() {
        let digest = hmac_sha256(&[0x0b; 20], b"Hi There");
        assert_eq!(
            hex_lower(&digest),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    /// 校验 SigV4 会生成 authorization 和 canonical request。
    #[test]
    fn sigv4_signs_request_headers() {
        let now = Utc.with_ymd_and_hms(2015, 8, 30, 12, 36, 0).unwrap();
        let credentials = AwsCredentials {
            access_key_id: "AKIDEXAMPLE".to_string(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_string(),
            session_token: None,
        };
        let signed = sign_aws_sigv4(
            AwsSigV4Request {
                method: "GET",
                url: "https://example.amazonaws.com/test?b=2&a=1",
                region: "us-east-1",
                service: "service",
                body: b"",
                headers: HeaderMap::new(),
                now,
            },
            &credentials,
        )
        .unwrap();
        assert!(signed.headers.contains_key("authorization"));
        assert!(signed.canonical_request.contains("GET\n/test\na=1&b=2\n"));
        assert!(signed.string_to_sign.contains("AWS4-HMAC-SHA256"));
    }

    /// 校验 bearer 配置前缀可以被识别。
    #[test]
    fn bearer_token_reads_prefixed_api_key() {
        assert_eq!(
            azure_bearer_token("bearer: azure-token").as_deref(),
            Some("azure-token")
        );
        assert_eq!(
            google_bearer_token("bearer: google-token").as_deref(),
            Some("google-token")
        );
    }

    /// 校验 AWS credential status 优先报告 api_key 静态凭据来源。
    #[test]
    fn aws_credential_status_reports_api_key_source() {
        let status = aws_credential_status(Some("AKID:SECRET"));
        assert!(status.configured);
        assert_eq!(status.source, "api_key");
        assert_eq!(status.profile, None);
        assert_eq!(status.shared_credentials_path, None);
    }

    /// 校验 AWS credential status 可报告 env 静态凭据来源。
    #[test]
    fn aws_credential_status_reports_env_source() {
        let _lock = env_lock().lock().unwrap();
        let _clear = EnvVarGuard::clear(&[
            "AWS_SHARED_CREDENTIALS_FILE",
            "AWS_PROFILE",
            "AWS_ACCESS_KEY",
            "AWS_SECRET_KEY",
        ]);
        let _env = EnvVarGuard::set_many(&[
            ("AWS_ACCESS_KEY_ID", "AKID"),
            ("AWS_SECRET_ACCESS_KEY", "SECRET"),
        ]);

        let status = aws_credential_status(None);

        assert!(status.configured);
        assert_eq!(status.source, "env");
    }

    /// 校验 Azure Identity 状态检测 client credentials，但不声称 SDK 链路已完成。
    #[test]
    fn azure_identity_status_detects_client_credentials_env() {
        let _lock = env_lock().lock().unwrap();
        let _env = EnvVarGuard::set_many(&[
            ("AZURE_CLIENT_ID", "client"),
            ("AZURE_TENANT_ID", "tenant"),
            ("AZURE_CLIENT_SECRET", "secret"),
        ]);

        let status = azure_identity_status("");

        assert!(status.client_credentials_configured);
        assert!(!status.bearer_or_key_configured);
    }

    /// 校验 Google service account JSON 只做结构审计，不伪造 OAuth token。
    #[test]
    fn google_service_account_json_status_detects_valid_shape() {
        let parsed = parse_google_service_account_json(
            r#"{
                "type": "service_account",
                "client_email": "svc@example.iam.gserviceaccount.com",
                "private_key": "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n",
                "token_uri": "https://oauth2.googleapis.com/token"
            }"#,
        );

        assert!(parsed.valid);
        assert_eq!(
            parsed.client_email.as_deref(),
            Some("svc@example.iam.gserviceaccount.com")
        );
    }

    #[test]
    fn google_token_uri_rejects_redirect_and_ssrf_endpoints() {
        assert!(validate_google_token_uri("https://oauth2.googleapis.com/token").is_ok());
        assert!(validate_google_token_uri("http://oauth2.googleapis.com/token").is_err());
        assert!(validate_google_token_uri("https://127.0.0.1/token").is_err());
        assert!(
            validate_google_token_uri("https://oauth2.googleapis.com.evil.test/token").is_err()
        );
        assert!(
            validate_google_token_uri("https://oauth2.googleapis.com/token?next=evil").is_err()
        );
    }

    /// 校验 Bedrock event-stream payload 可转为 Anthropic SSE data 行。
    #[test]
    fn bedrock_stream_payload_to_sse_data_line_handles_direct_json() {
        let line = bedrock_stream_payload_to_sse_data_line(
            br#"{"type":"message_start","message":{"id":"m"}}"#,
        )
        .unwrap();
        assert!(line.starts_with("data: "));
        assert!(line.contains("message_start"));
    }

    /// 校验 Bedrock bytes 字段 base64 包装。
    #[test]
    fn bedrock_stream_payload_to_sse_data_line_handles_bytes_field() {
        use base64::Engine;
        let inner = r#"{"type":"content_block_delta","delta":{"text":"hi"}}"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(inner.as_bytes());
        let payload = format!(r#"{{"bytes":"{b64}"}}"#);
        let line = bedrock_stream_payload_to_sse_data_line(payload.as_bytes()).unwrap();
        assert!(line.contains("content_block_delta"));
    }

    /// 校验 Google auth status 会区分 bearer/API key 与 ADC 文件配置。
    #[test]
    fn google_auth_status_reports_bearer_or_key_without_adc() {
        let _lock = env_lock().lock().unwrap();
        let _clear = EnvVarGuard::clear(&["GOOGLE_APPLICATION_CREDENTIALS"]);

        let status = google_auth_status("bearer: token");

        assert!(status.bearer_or_key_configured);
        assert!(!status.application_credentials_configured);
        assert!(!status.service_account_json_valid);
    }
}
