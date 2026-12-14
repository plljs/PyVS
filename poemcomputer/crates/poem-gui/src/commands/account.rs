//! 账号:登录(含图片验证码、两步验证)/注册/资料/改密码/两步验证/设备管理。
//! 协议实现见 `poem_android::login`;成功后保存 `Credentials` 并重启手机中继会话。
//! 已登录接口返回 401(令牌失效)时清本地凭据、停止中继,并返回 `gui.account.session_expired`。

use crate::error::GuiError;
use poem_android::HappyError;
use poem_android::credentials::Credentials;
use poem_android::http::Http;
use poem_android::login::{self, Captcha, DeviceInfo, LoginOutcome, LoginStep, TwoFactorPending};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;

const AUTH_TIMEOUT: Duration = Duration::from_secs(45);
const CAPTCHA_TIMEOUT: Duration = Duration::from_secs(15);

/// 密码已通过、等待两步验证码的登录。
static PENDING_2FA: Mutex<Option<TwoFactorPending>> = Mutex::new(None);

#[derive(Serialize)]
pub struct AccountStatus {
    pub logged_in: bool,
    pub username: Option<String>,
    pub server: Option<String>,
    pub default_server: String,
    /// 登录第一步通过但还需两步验证码(此时 `logged_in == false`)。
    pub two_factor_required: bool,
    /// 服务器是否开放注册(取不到时按开放处理)。
    pub registration_enabled: bool,
}

#[derive(Serialize)]
pub struct CaptchaImage {
    pub id: String,
    pub svg: String,
}

fn err(code: &str, key: &str, detail: impl ToString) -> GuiError {
    GuiError::coded(code, key, detail.to_string())
}

fn cache_scope(server: &str, username: &str) -> String {
    let public = Credentials::default_path()
        .and_then(|p| Credentials::load(&p).ok())
        .filter(|c| c.server_url == server)
        .map(|c| c.content_public_key)
        .unwrap_or_default();
    crate::sync_cache::scope(server, &format!("{username}\n{public}"))
}

/// 默认 Happy 服务器；可被环境变量 `HAPPY_SERVER_URL` 覆盖。
const DEFAULT_SERVER: &str = "https://www.poemai.top:27197";

pub(super) fn default_server() -> String {
    std::env::var("HAPPY_SERVER_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

/// 校验并规范化服务器地址：只接受 http/https。
pub(super) fn normalize_server(input: &str) -> Result<String, GuiError> {
    let trimmed = input.trim();
    let url = url::Url::parse(trimmed)
        .map_err(|e| err("gui.mobile.invalid_server", "gui.mobile.invalidServer", e))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(err(
            "gui.mobile.invalid_server",
            "gui.mobile.invalidServer",
            format!("unsupported scheme: {}", url.scheme()),
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// 断开：停止中继并删除本机保存的凭据。
fn disconnect() -> Result<(), GuiError> {
    crate::mobile_relay::stop();
    clear_credentials();
    let path = Credentials::default_path().ok_or_else(|| {
        err(
            "gui.mobile.no_data_dir",
            "gui.mobile.noDataDir",
            "user data directory not found",
        )
    })?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(
            "gui.mobile.disconnect_failed",
            "gui.mobile.disconnectFailed",
            e,
        )),
    }
}

fn map_net(e: HappyError) -> GuiError {
    match &e {
        HappyError::Api {
            status,
            message,
            code,
            data,
        } => {
            let key = login::error_message_key(*status, code.as_deref());
            if code.as_deref() == Some("account_banned") {
                // 详情格式:until=<毫秒时间戳或空>|reason=<原因>,前端据此弹窗
                let until = data["bannedUntil"]
                    .as_i64()
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let reason = data["reason"].as_str().unwrap_or("");
                return err(
                    "gui.account.banned",
                    key,
                    format!("until={until}|reason={reason}"),
                );
            }
            if *status >= 500
                && !matches!(
                    code.as_deref(),
                    Some("email_unavailable" | "email_send_failed")
                )
            {
                let mut error = err(
                    "gui.account.server_error",
                    "gui.account.serverError",
                    format!("HTTP {status}: {message}"),
                );
                error.retryable = true;
                return error;
            }
            let mut error = err("gui.account.api_error", key, message);
            error.provider_code = code.clone();
            if let Some(seconds) = data["retryAfter"]
                .as_u64()
                .filter(|seconds| *seconds <= 86400)
            {
                error = error.param("retryAfter", seconds);
            } else if *status == 429 {
                error = error.param("retryAfter", 60);
            }
            error
        }
        HappyError::Usage(_) => err("gui.account.failed", "gui.account.failed", e),
        _ => err(
            "gui.mobile.server_unreachable",
            "gui.mobile.serverUnreachable",
            e,
        ),
    }
}

/// Bound the complete operation, including optional recovery requests. Dropping
/// a timed-out future prevents it from later persisting a successful login.
async fn bounded_account_request<T>(
    timeout: Duration,
    request: impl std::future::Future<Output = Result<T, HappyError>>,
) -> Result<T, GuiError> {
    match tokio::time::timeout(timeout, request).await {
        Ok(result) => result.map_err(map_net),
        Err(_) => {
            let mut error = err(
                "gui.account.timeout",
                "gui.account.requestTimeout",
                "account request timed out",
            );
            error.retryable = true;
            Err(error)
        }
    }
}

async fn account_device() -> Result<DeviceInfo, HappyError> {
    // Device discovery invokes OS commands on Windows; never block the async
    // executor, otherwise even the timeout cannot wake up on schedule.
    tokio::task::spawn_blocking(DeviceInfo::this_device)
        .await
        .map_err(|error| HappyError::Usage(error.to_string()))
}

fn session_expired() -> GuiError {
    err(
        "gui.account.session_expired",
        "gui.account.sessionExpired",
        "session expired",
    )
}

/// 已登录接口的错误处理:令牌失效则清本地状态。
fn map_authed(e: HappyError) -> GuiError {
    if login::is_session_expired(&e) {
        clear_local();
        return session_expired();
    }
    map_net(e)
}

fn clear_local() {
    crate::mobile_relay::stop();
    clear_credentials();
}

/// 清本地凭据、用户名记录和待处理的两步验证(不停止中继;中继自己因令牌被拒退出时用)。
pub(crate) fn clear_credentials() {
    if let (Some(creds), Some(username)) = (
        Credentials::default_path().and_then(|p| Credentials::load(&p).ok()),
        login::load_username(),
    ) {
        crate::sync_cache::clear(&crate::sync_cache::scope(
            &creds.server_url,
            &format!("{}\n{}", username, creds.content_public_key),
        ));
    }
    login::clear_username();
    if let Some(p) = Credentials::default_path() {
        let _ = std::fs::remove_file(p);
    }
    *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn status_of(
    username: Option<String>,
    creds: Option<&Credentials>,
    two_factor: bool,
) -> AccountStatus {
    AccountStatus {
        logged_in: username.is_some() && !two_factor,
        username,
        server: creds.map(|c| c.server_url.clone()),
        default_server: default_server(),
        two_factor_required: two_factor,
        registration_enabled: true,
    }
}

fn persist(outcome: LoginOutcome) -> Result<AccountStatus, GuiError> {
    if let (Some(old), Some(username)) = (
        Credentials::default_path().and_then(|p| Credentials::load(&p).ok()),
        login::load_username(),
    ) {
        if old.server_url != outcome.credentials.server_url
            || old.content_public_key != outcome.credentials.content_public_key
            || username != outcome.username
        {
            crate::sync_cache::clear(&crate::sync_cache::scope(
                &old.server_url,
                &format!("{}\n{}", username, old.content_public_key),
            ));
        }
    }
    let path = Credentials::default_path().ok_or_else(|| {
        err(
            "gui.mobile.no_data_dir",
            "gui.mobile.noDataDir",
            "user data directory not found",
        )
    })?;
    outcome
        .credentials
        .save(&path)
        .map_err(|e| err("gui.mobile.save_failed", "gui.mobile.saveFailed", e))?;
    login::save_username(&outcome.username)
        .map_err(|e| err("gui.mobile.save_failed", "gui.mobile.saveFailed", e))?;
    *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = None;
    crate::mobile_relay::stop();
    crate::mobile_relay::ensure_started();
    crate::model_sync_push::schedule_push();
    Ok(status_of(
        Some(outcome.username),
        Some(&outcome.credentials),
        false,
    ))
}

fn server_of(server: Option<String>) -> Result<String, GuiError> {
    match server.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => normalize_server(s),
        None => normalize_server(&default_server()),
    }
}

/// 已登录上下文:`(http, server, token, username)`。
fn authed() -> Result<(Http, String, String, String), GuiError> {
    let creds = Credentials::default_path()
        .and_then(|p| Credentials::load(&p).ok())
        .ok_or_else(session_expired)?;
    let username = login::load_username().ok_or_else(session_expired)?;
    let http = Http::new(&creds.server_url, Some(&creds.token));
    Ok((http, creds.server_url, creds.token, username))
}

/// 当前账号状态:只有凭据和用户名记录都在才算已登录(扫码配对的凭据没有用户名)。
/// 同时查询服务器是否开放注册。这个查询**不能拖住界面**:服务器连不上时(例如凭据里是已下线的旧地址)
/// 最多等 3 秒就按"开放"处理,否则点开账号窗口会白屏等 60 秒。
#[tauri::command]
pub async fn account_status(server: Option<String>) -> Result<AccountStatus, GuiError> {
    let creds = Credentials::default_path().and_then(|p| Credentials::load(&p).ok());
    let username = creds.as_ref().and_then(|_| login::load_username());
    let mut st = status_of(username, creds.as_ref(), false);
    let url = match (&creds, server) {
        (Some(c), _) => Some(c.server_url.clone()),
        (None, s) => server_of(s).ok().or_else(|| server_of(None).ok()),
    };
    if let Some(url) = url {
        let http = Http::new(&url, None);
        let probe = http.get_json("/v1/login/config");
        if let Ok(Ok(v)) = tokio::time::timeout(std::time::Duration::from_secs(3), probe).await {
            st.registration_enabled = v["registrationEnabled"].as_bool().unwrap_or(true);
        }
    }
    Ok(st)
}

#[tauri::command]
pub async fn account_captcha(server: Option<String>) -> Result<CaptchaImage, GuiError> {
    let server = server_of(server)?;
    let (id, svg) = bounded_account_request(CAPTCHA_TIMEOUT, login::fetch_captcha(&server)).await?;
    Ok(CaptchaImage { id, svg })
}

#[tauri::command]
pub async fn account_login(
    server: Option<String>,
    username: String,
    password: String,
    captcha_id: String,
    captcha_code: String,
) -> Result<AccountStatus, GuiError> {
    let server = server_of(server)?;
    let captcha = Captcha {
        id: captcha_id,
        code: captcha_code.trim().to_string(),
    };
    let step = bounded_account_request(AUTH_TIMEOUT, async {
        let device = account_device().await?;
        login::login(&server, username.trim(), &password, &captcha, &device).await
    })
    .await?;
    match step {
        LoginStep::Done(outcome) => persist(outcome),
        LoginStep::TwoFactor(p) => {
            let name = p.username.clone();
            *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
            let mut st = status_of(Some(name), None, true);
            st.server = Some(server);
            Ok(st)
        }
    }
}

#[tauri::command]
pub async fn account_login_2fa(
    server: Option<String>,
    totp_code: String,
) -> Result<AccountStatus, GuiError> {
    let server = server_of(server)?;
    let pending = PENDING_2FA
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| {
            err(
                "gui.account.api_error",
                "gui.account.err.challengeExpired",
                "no pending 2fa login",
            )
        })?;
    match bounded_account_request(
        AUTH_TIMEOUT,
        login::login_2fa(&server, &pending, &totp_code),
    )
    .await
    {
        Ok(outcome) => persist(outcome),
        Err(e) => {
            // 挑战过期:丢弃,让前端回到密码步骤。
            if e.message_key == "gui.account.err.challengeExpired" {
                *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn account_register(
    server: Option<String>,
    username: String,
    password: String,
    captcha_id: String,
    captcha_code: String,
    email: Option<String>,
    email_challenge_id: Option<String>,
    email_code: Option<String>,
) -> Result<AccountStatus, GuiError> {
    let server = server_of(server)?;
    let captcha = Captcha {
        id: captcha_id,
        code: captcha_code.trim().to_string(),
    };
    let outcome = bounded_account_request(AUTH_TIMEOUT, async {
        let device = account_device().await?;
        login::register_with_email(
            &server,
            username.trim(),
            &password,
            &captcha,
            &device,
            Some((
                email.as_deref().unwrap_or(""),
                email_challenge_id.as_deref().unwrap_or(""),
                email_code.as_deref().unwrap_or(""),
            )),
        )
        .await
    })
    .await?;
    // 注册成功即已登录(服务器返回 token)。
    persist(outcome)
}

/// 放弃待处理的两步验证登录。
#[tauri::command]
pub fn account_cancel_2fa() {
    *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Cosmetic fields only; authorization and security settings always refresh online.
#[tauri::command]
pub async fn account_cached_profile() -> Result<Option<Value>, GuiError> {
    let (_, server, token, username) = authed()?;
    let scope = cache_scope(&server, &username);
    let cached = tokio::task::spawn_blocking(move || crate::sync_cache::read(&scope, "profile"))
        .await
        .ok()
        .flatten();
    let current = authed()?;
    if current.1 != server || current.2 != token || current.3 != username {
        return Err(session_expired());
    }
    Ok(cached.map(|v| json!({"nickname":v["nickname"], "avatar":v["avatar"]})))
}

#[tauri::command]
pub async fn account_profile() -> Result<Value, GuiError> {
    let (http, server, token, username) = authed()?;
    let scope = cache_scope(&server, &username);
    let cached = crate::sync_cache::read(&scope, "profile");
    let path = cached
        .as_ref()
        .and_then(|v| v["revision"].as_str())
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|v| format!("/v1/account/me?known={v}"))
        .unwrap_or_else(|| "/v1/account/me".into());
    match http.get_json(&path).await {
        Ok(value) => {
            // Do not publish a response belonging to a login that ended in flight.
            let current = authed()?;
            if current.1 != server || current.2 != token || current.3 != username {
                return Err(session_expired());
            }
            if value["notModified"] == true {
                if let Some(cached) = cached {
                    return Ok(cached);
                }
            }
            crate::sync_cache::write(&scope, "profile", &value);
            Ok(value)
        }
        Err(e) => {
            if !matches!(&e, HappyError::Api { .. }) {
                let current = authed()?;
                if current.1 != server || current.2 != token || current.3 != username {
                    return Err(session_expired());
                }
                if let Some(cached) = cached {
                    return Ok(cached);
                }
            }
            Err(map_authed(e))
        }
    }
}

/// `fields` 只转发 nickname/avatar/phone/email;缺省 = 不改,`null` 或 `""` = 清空。
#[tauri::command]
pub async fn account_update_profile(fields: Value) -> Result<Value, GuiError> {
    let (http, server, token, username) = authed()?;
    let scope = cache_scope(&server, &username);
    let mut body = serde_json::Map::new();
    for k in ["nickname", "avatar", "phone", "email"] {
        if let Some(v) = fields.get(k) {
            body.insert(k.to_string(), v.clone());
        }
    }
    let value = http
        .put_json("/v1/account/me", &Value::Object(body))
        .await
        .map_err(map_authed)?;
    let current = authed()?;
    if current.1 != server || current.2 != token || current.3 != username {
        return Err(session_expired());
    }
    crate::sync_cache::clear(&scope);
    Ok(value)
}

/// 只读:用登录密码在本地解出 master 并返回恢复码字符串,仅供界面展示。
/// 不上传 master、不写日志、不落盘。
#[tauri::command]
pub async fn account_show_recovery_code(password: String) -> Result<String, GuiError> {
    let (_, server, token, username) = authed()?;
    login::recovery_code_with_password(&server, &token, &username, &password)
        .await
        .map_err(map_authed)
}

#[tauri::command]
pub async fn account_change_password(
    old_password: String,
    new_password: String,
    email_challenge_id: Option<String>,
    email_code: Option<String>,
) -> Result<(), GuiError> {
    let (_, server, token, username) = authed()?;
    let new_token = login::change_password_with_email(
        &server,
        &token,
        &username,
        &old_password,
        &new_password,
        Some((
            email_challenge_id.as_deref().unwrap_or(""),
            email_code.as_deref().unwrap_or(""),
        )),
    )
    .await
    .map_err(map_authed)?;
    let path = Credentials::default_path().ok_or_else(|| {
        err(
            "gui.mobile.no_data_dir",
            "gui.mobile.noDataDir",
            "user data directory not found",
        )
    })?;
    let mut creds = Credentials::load(&path)
        .map_err(|e| err("gui.mobile.save_failed", "gui.mobile.saveFailed", e))?;
    let (_, current_server, current_token, current_username) = authed()?;
    if current_server != server || current_token != token || current_username != username {
        return Err(err(
            "gui.mobile.account_changed",
            "gui.mobile.authExpired",
            "account changed during password update",
        ));
    }
    creds.token = new_token;
    creds
        .save(&path)
        .map_err(|e| err("gui.mobile.save_failed", "gui.mobile.saveFailed", e))?;
    crate::mobile_relay::stop();
    crate::mobile_relay::ensure_started();
    Ok(())
}

#[tauri::command]
pub async fn account_2fa_setup() -> Result<Value, GuiError> {
    let (http, ..) = authed()?;
    http.post_json("/v1/account/2fa/setup", &json!({}))
        .await
        .map_err(map_authed)
}

#[tauri::command]
pub async fn account_2fa_enable(
    code: String,
    email_challenge_id: Option<String>,
    email_code: Option<String>,
) -> Result<Value, GuiError> {
    let (http, ..) = authed()?;
    http.post_json(
        "/v1/account/2fa/enable",
        &json!({"code": code.trim(),"emailChallengeId":email_challenge_id,"emailCode":email_code}),
    )
    .await
    .map_err(map_authed)
}

#[tauri::command]
pub async fn account_2fa_disable(
    code: String,
    email_challenge_id: Option<String>,
    email_code: Option<String>,
) -> Result<Value, GuiError> {
    let (http, ..) = authed()?;
    http.post_json(
        "/v1/account/2fa/disable",
        &json!({"code": code.trim(),"emailChallengeId":email_challenge_id,"emailCode":email_code}),
    )
    .await
    .map_err(map_authed)
}

#[tauri::command]
pub async fn account_send_email_code(
    server: Option<String>,
    purpose: String,
    email: Option<String>,
) -> Result<Value, GuiError> {
    let body = json!({"purpose":purpose,"email":email});
    if matches!(purpose.as_str(), "register" | "reset-password") {
        let server = server_of(server)?;
        bounded_account_request(
            AUTH_TIMEOUT,
            Http::new(&server, None).post_json("/v1/login/email/code", &body),
        )
        .await
    } else {
        let (http, ..) = authed()?;
        http.post_json("/v1/account/email/code", &body)
            .await
            .map_err(map_authed)
    }
}

#[tauri::command]
pub async fn account_reset_password_email(
    server: Option<String>,
    email: String,
    new_password: String,
    email_challenge_id: String,
    email_code: String,
) -> Result<(), GuiError> {
    let server = server_of(server)?;
    bounded_account_request(
        AUTH_TIMEOUT,
        login::reset_password_email(
            &server,
            &email,
            &new_password,
            &email_challenge_id,
            &email_code,
        ),
    )
    .await
}

#[tauri::command]
pub async fn account_bind_email(
    email: String,
    email_challenge_id: String,
    email_code: String,
    old_email_challenge_id: Option<String>,
    old_email_code: Option<String>,
) -> Result<Value, GuiError> {
    let (http, server, token, username) = authed()?;
    let value = http.post_json("/v1/account/email/bind", &json!({"email":email,"emailChallengeId":email_challenge_id,"emailCode":email_code,"oldEmailChallengeId":old_email_challenge_id,"oldEmailCode":old_email_code})).await.map_err(map_authed)?;
    let current = authed()?;
    if current.1 != server || current.2 != token || current.3 != username {
        return Err(session_expired());
    }
    let path = Credentials::default_path().ok_or_else(session_expired)?;
    let mut creds = Credentials::load(&path).map_err(|_| session_expired())?;
    creds.token = value["token"]
        .as_str()
        .ok_or_else(session_expired)?
        .to_string();
    creds
        .save(&path)
        .map_err(|e| err("gui.mobile.save_failed", "gui.mobile.saveFailed", e))?;
    crate::sync_cache::clear(&cache_scope(&server, &username));
    crate::mobile_relay::stop();
    crate::mobile_relay::ensure_started();
    Ok(value)
}

#[tauri::command]
pub async fn account_devices() -> Result<Value, GuiError> {
    let (http, ..) = authed()?;
    http.get_json("/v1/account/devices")
        .await
        .map_err(map_authed)
}

#[tauri::command]
pub async fn account_remove_device(id: i64) -> Result<(), GuiError> {
    let (http, ..) = authed()?;
    http.delete_json(&format!("/v1/account/devices/{id}"))
        .await
        .map_err(map_authed)?;
    Ok(())
}

/// 模型同步状态(上次时间/结果/供应商数)。
#[tauri::command]
pub fn account_sync_status() -> crate::model_sync_push::SyncStatus {
    crate::model_sync_push::status()
}

/// 立即把电脑上的模型供应商同步到手机(经中继,端到端加密)。
#[tauri::command]
pub async fn account_sync_models() -> Result<crate::model_sync_push::SyncStatus, GuiError> {
    Ok(crate::model_sync_push::push_now().await)
}

/// 退出登录:best-effort 通知服务器,然后停止中继并删除本地凭据与用户名记录。
#[tauri::command]
pub async fn account_logout() -> Result<(), GuiError> {
    if let Ok((http, ..)) = authed() {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            http.post_json("/v1/account/logout", &json!({})),
        )
        .await;
    }
    crate::mobile_relay::stop();
    login::clear_username();
    *PENDING_2FA.lock().unwrap_or_else(|e| e.into_inner()) = None;
    disconnect()
}

#[cfg(test)]
mod server_tests {
    use super::*;

    #[test]
    fn server_failures_keep_http_status_and_detail() {
        let error = map_net(HappyError::Api {
            status: 500,
            message: "Internal error".into(),
            code: None,
            data: Value::Null,
        });
        assert_eq!(error.code, "gui.account.server_error");
        assert_eq!(error.detail, "HTTP 500: Internal error");
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn stalled_account_request_returns_retryable_timeout() {
        let error = bounded_account_request::<()>(Duration::from_millis(1), std::future::pending())
            .await
            .unwrap_err();
        assert_eq!(error.code, "gui.account.timeout");
        assert_eq!(error.message_key, "gui.account.requestTimeout");
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn completed_account_request_preserves_success_and_api_errors() {
        assert_eq!(
            bounded_account_request(Duration::from_secs(1), async { Ok(42) })
                .await
                .unwrap(),
            42
        );
        let error = bounded_account_request::<()>(Duration::from_secs(1), async {
            Err(crate::commands::account::HappyError::Api {
                status: 422,
                message: "bad captcha".into(),
                code: Some("captcha_invalid".into()),
                data: Value::Null,
            })
        })
        .await
        .unwrap_err();
        assert_eq!(error.message_key, "gui.account.err.captchaInvalid");
    }

    #[test]
    fn server_must_be_http_or_https() {
        assert_eq!(normalize_server(" http://h:1/ ").unwrap(), "http://h:1");
        assert_eq!(normalize_server("https://a.b").unwrap(), "https://a.b");
        assert!(normalize_server("ftp://x").is_err());
        assert!(normalize_server("javascript:alert(1)").is_err());
        assert!(normalize_server("not a url").is_err());
        assert!(normalize_server("").is_err());
    }
}
