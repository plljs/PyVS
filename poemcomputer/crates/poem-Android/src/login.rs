//! 账号登录(协议见 `D:\poem\ACCOUNT_LOGIN_PROTOCOL.md`)。
//!
//! 流程:
//! - 注册:随机 masterSecret(32B) + 随机 salt(16B) → PBKDF2 派生 authKey/wrapKey →
//!   wrappedSecret = AES-256-GCM(wrapKey, masterSecret) → ed25519 签名 challenge → `/v1/login/register`。
//! - 登录:`/v1/login/salt` → 本地派生 → `/v1/login/login` → 用 wrapKey 解开 wrappedSecret。
//! - 之后由 masterSecret 推导 content 公钥,产出 [`Credentials`]。
//!
//! content 公钥推导,逐步对照 Kotlin(`poemandroid/happy-crypto`):
//! 1. `AccountEncryption.init`:`contentDataKey = deriveKey(master, "Happy EnCoder", ["content"])`。
//! 2. `KeyDerivation.kt::deriveKey`:
//!    - root:`I = HMAC-SHA512(key = utf8("Happy EnCoder Master Seed"), data = master)`,
//!      `key = I[0..32]`,`chainCode = I[32..64]`;
//!    - 每个 path 元素:`I = HMAC-SHA512(key = chainCode, data = 0x00 || utf8(index))`,同样切分;
//!    - 结果取最后一层的 `key`。
//! 3. `Sodium.boxSeedKeypair(seed)`:`sk = SHA-512(seed)[0..32]`,`pk = X25519(sk, basepoint)`
//!    (X25519 自带 clamp,`crypto_box::SecretKey::public_key` 同样)。取 `pk`。
//! 4. 签名:`AuthChallenge.create(secret)`:`keyPair = ed25519 seed keypair(secret)`,
//!    `challenge = 32 随机字节`,`signature = ed25519_detached(challenge, keyPair)`(对原始 32 字节签名),
//!    `publicKey = keyPair.publicKey`。三者都用标准 base64。

use crate::credentials::Credentials;
use crate::http::Http;
use crate::{HappyError, crypto};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use crypto_box::SecretKey;
use ed25519_dalek::SigningKey;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::path::PathBuf;

pub const DEFAULT_ITERATIONS: u32 = 210_000;

/// New credentials follow the recovery endpoint policy; existing login passwords remain usable.
pub fn validate_new_password(password: &str) -> Result<(), HappyError> {
    if (8..=64).contains(&password.encode_utf16().count())
        && password.bytes().any(|c| c.is_ascii_alphabetic())
        && password.bytes().any(|c| c.is_ascii_digit())
        && !password
            .chars()
            .any(|c| c.is_whitespace() || c == '\u{feff}')
    {
        return Ok(());
    }
    Err(HappyError::Api {
        status: 422,
        message: "Use 8–64 characters with letters and numbers, without spaces".into(),
        code: Some("password_invalid".into()),
        data: Value::Null,
    })
}
const MIN_ITERATIONS: u32 = 100_000;
const MAX_ITERATIONS: u32 = 5_000_000;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

/// 登录/注册成功后的结果。
#[derive(Debug, Clone)]
pub struct LoginOutcome {
    pub username: String,
    pub credentials: Credentials,
}

/// `dk = PBKDF2-HMAC-SHA256(password, salt, iterations, 64)`;返回 `(authKey, wrapKey)`。
pub fn derive_keys(password: &str, salt: &[u8], iterations: u32) -> ([u8; 32], [u8; 32]) {
    let mut dk = [0u8; 64];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut dk);
    let mut auth = [0u8; 32];
    let mut wrap = [0u8; 32];
    auth.copy_from_slice(&dk[..32]);
    wrap.copy_from_slice(&dk[32..]);
    (auth, wrap)
}

/// `base64( nonce(12) || AES-256-GCM(wrapKey, nonce, master) )`。
pub fn wrap_secret_with_nonce(
    wrap_key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    master: &[u8; 32],
) -> String {
    let ct = Aes256Gcm::new(wrap_key.into())
        .encrypt(Nonce::from_slice(nonce), master.as_ref())
        .expect("aes-gcm 加密");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct);
    crypto::b64(&out)
}

pub fn wrap_secret(wrap_key: &[u8; 32], master: &[u8; 32]) -> String {
    wrap_secret_with_nonce(wrap_key, &rand::random(), master)
}

/// 解开 wrappedSecret;密码错误(tag 校验失败)或格式不对返回错误。
pub fn unwrap_secret(wrap_key: &[u8; 32], wrapped_b64: &str) -> Result<[u8; 32], HappyError> {
    let bytes = crypto::unb64(wrapped_b64)?;
    if bytes.len() != NONCE_LEN + 32 + 16 {
        return Err(HappyError::Usage("wrappedSecret 长度不对".into()));
    }
    let plain = Aes256Gcm::new(wrap_key.into())
        .decrypt(Nonce::from_slice(&bytes[..NONCE_LEN]), &bytes[NONCE_LEN..])
        .map_err(|_| HappyError::Usage("无法解开账号密钥(密码不对?)".into()))?;
    plain
        .try_into()
        .map_err(|_| HappyError::Usage("账号密钥长度不是 32".into()))
}

fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    let mut mac = <Hmac<Sha512> as Mac>::new_from_slice(key).expect("hmac 接受任意长度密钥");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// 对应 Kotlin `deriveKey(master, usage, path)`。
pub fn derive_key(master: &[u8], usage: &str, path: &[&str]) -> [u8; 32] {
    let split = |i: [u8; 64]| {
        let mut key = [0u8; 32];
        let mut chain = [0u8; 32];
        key.copy_from_slice(&i[..32]);
        chain.copy_from_slice(&i[32..]);
        (key, chain)
    };
    let (mut key, mut chain) = split(hmac_sha512(
        format!("{usage} Master Seed").as_bytes(),
        master,
    ));
    for index in path {
        let mut data = vec![0u8];
        data.extend_from_slice(index.as_bytes());
        (key, chain) = split(hmac_sha512(&chain, &data));
    }
    key
}

/// 模型同步密钥:`deriveKey(master, "Poem Sync", ["models","v1"])`。
pub fn sync_key(master: &[u8; 32]) -> [u8; 32] {
    derive_key(master, "Poem Sync", &["models", "v1"])
}

/// 对应 Kotlin `Sodium.boxSeedKeypair(seed).publicKey`。
pub fn box_seed_public_key(seed: &[u8; 32]) -> [u8; 32] {
    let digest = Sha512::digest(seed);
    let mut sk = [0u8; 32];
    sk.copy_from_slice(&digest[..32]);
    *SecretKey::from(sk).public_key().as_bytes()
}

/// 对应 `AccountEncryption.contentPublicKey`。
pub fn content_public_key(master: &[u8; 32]) -> [u8; 32] {
    box_seed_public_key(&derive_key(master, "Happy EnCoder", &["content"]))
}

/// `AuthChallenge.create`:`(publicKey, challenge, signature)`,标准 base64。
pub fn auth_challenge_with(master: &[u8; 32], challenge: &[u8; 32]) -> (String, String, String) {
    let public = SigningKey::from_bytes(master).verifying_key().to_bytes();
    let sig = crypto::sign_detached(master, challenge);
    (
        crypto::b64(&public),
        crypto::b64(challenge),
        crypto::b64(&sig),
    )
}

pub fn auth_challenge(master: &[u8; 32]) -> (String, String, String) {
    auth_challenge_with(master, &rand::random())
}

/// 用户名规则:3~32 位 `[A-Za-z0-9_.-]`。
pub fn validate_username(name: &str) -> Result<(), HappyError> {
    let ok = (3..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    if ok {
        Ok(())
    } else {
        Err(HappyError::Usage(
            "用户名需 3~32 位,只能含字母、数字、_ . -".into(),
        ))
    }
}

fn str_field(v: &Value, k: &str) -> Result<String, HappyError> {
    v[k].as_str()
        .map(str::to_string)
        .ok_or_else(|| HappyError::Http(format!("响应缺少 {k}")))
}

fn finish(server: &str, token: &str, username: String, master: &[u8; 32]) -> LoginOutcome {
    let mut credentials =
        Credentials::new(server, token, content_public_key(master), rand::random());
    credentials.sync_key = Some(crypto::b64(&sync_key(master)));
    LoginOutcome {
        username,
        credentials,
    }
}

async fn derive_blocking(
    password: String,
    salt: Vec<u8>,
    iterations: u32,
) -> Result<([u8; 32], [u8; 32]), HappyError> {
    tokio::task::spawn_blocking(move || derive_keys(&password, &salt, iterations))
        .await
        .map_err(|e| HappyError::Usage(format!("派生任务失败: {e}")))
}

/// 图片验证码答案(id 来自 `/v1/login/captcha`)。只用于 [`verify_captcha`] 换取一次性 ticket。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Captcha {
    pub id: String,
    pub code: String,
}

/// 验证码核验的场景:ticket 只能用于它声明的场景。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptchaScene {
    Login,
    Register,
}

impl CaptchaScene {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptchaScene::Login => "login",
            CaptchaScene::Register => "register",
        }
    }
}

/// `POST /v1/login/captcha/verify` 请求体。
pub fn verify_body(captcha: &Captcha, scene: CaptchaScene) -> Value {
    json!({"id": captcha.id, "code": captcha.code, "scene": scene.as_str()})
}

/// 解析核验响应,取出一次性 `ticket`。
pub fn parse_ticket(v: &Value) -> Result<String, HappyError> {
    str_field(unwrap_data(v), "ticket")
}

/// 统一核验验证码,返回 ticket。错误 `422 captcha_invalid`(错/过期)时验证码已作废,调用方应换新验证码。
pub async fn verify_captcha(
    server: &str,
    captcha: &Captcha,
    scene: CaptchaScene,
) -> Result<String, HappyError> {
    let v = Http::new(server, None)
        .post_json("/v1/login/captcha/verify", &verify_body(captcha, scene))
        .await?;
    parse_ticket(&v)
}

/// 设备信息:登录/注册都要带。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    pub app_version: Option<String>,
    pub user_agent: Option<String>,
    pub mac: Option<String>,
}

/// 本机第一块可用网卡的 MAC（Windows 的 `getmac`）；取不到返回 None。
fn local_mac() -> Option<String> {
    #[cfg(windows)]
    {
        let out = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("getmac")
                .args(["/fo", "csv", "/nh"])
                .creation_flags(0x0800_0000)
                .output()
                .ok()?
        };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        for line in text.lines() {
            let first = line.split(',').next()?.trim().trim_matches('"').to_string();
            if first.len() == 17 && !first.contains("N/A") {
                return Some(first.replace('-', ":"));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 系统名和版本（Windows 用 `cmd /c ver` 的输出，取不到就只有名字）。
fn os_info() -> (String, Option<String>) {
    let name = if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    #[cfg(windows)]
    {
        let v = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("cmd")
                .args(["/c", "ver"])
                .creation_flags(0x0800_0000)
                .output()
                .ok()
        }
        .map(|o| {
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            t.split("Version")
                .nth(1)
                .map(|x| x.trim().trim_end_matches(']').to_string())
                .unwrap_or_default()
        });
        return (name.into(), v.filter(|s| !s.is_empty()));
    }
    #[cfg(not(windows))]
    (name.into(), None)
}

impl DeviceInfo {
    /// 本机:持久化的 deviceId + 计算机名 + windows。
    pub fn this_device() -> Self {
        let name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .map(|n| n.trim().chars().take(64).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "PoemAI Desktop".into());
        let (os_name, os_version) = os_info();
        let app_version = env!("CARGO_PKG_VERSION").to_string();
        let platform = if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        Self {
            id: device_id(),
            name,
            platform: platform.into(),
            user_agent: Some(format!(
                "PoemAI-Desktop/{app_version} ({os_name} {})",
                os_version.clone().unwrap_or_default()
            )),
            os_name: Some(os_name),
            os_version,
            app_version: Some(app_version),
            mac: local_mac(),
        }
    }
}

fn add_ticket_device(body: &mut Value, ticket: &str, device: &DeviceInfo) {
    body["captchaTicket"] = json!(ticket);
    body["deviceId"] = json!(device.id);
    body["deviceName"] = json!(device.name);
    body["platform"] = json!(device.platform);
    for (k, v) in [
        ("osName", &device.os_name),
        ("osVersion", &device.os_version),
        ("appVersion", &device.app_version),
        ("userAgent", &device.user_agent),
        ("mac", &device.mac),
    ] {
        if let Some(x) = v {
            body[k] = json!(x);
        }
    }
}

pub fn login_body(username: &str, auth: &[u8; 32], ticket: &str, device: &DeviceInfo) -> Value {
    let mut body = json!({"username": username, "authKey": crypto::b64(auth)});
    add_ticket_device(&mut body, ticket, device);
    body
}

#[allow(clippy::too_many_arguments)]
pub fn register_body(
    username: &str,
    salt: &[u8],
    iterations: u32,
    auth: &[u8; 32],
    wrapped: &str,
    master: &[u8; 32],
    ticket: &str,
    device: &DeviceInfo,
) -> Value {
    let (public_key, challenge, signature) = auth_challenge(master);
    let mut body = json!({
        "username": username,
        "salt": crypto::b64(salt),
        "iterations": iterations,
        "authKey": crypto::b64(auth),
        "wrappedSecret": wrapped,
        "publicKey": public_key,
        "challenge": challenge,
        "signature": signature,
    });
    add_ticket_device(&mut body, ticket, device);
    body
}

/// 兼容服务器偶尔套一层 `{"data": {...}}` 的响应。
fn unwrap_data(v: &Value) -> &Value {
    match v.get("data") {
        Some(d)
            if d.is_object()
                && v.get("token").is_none()
                && v.get("salt").is_none()
                && v.get("id").is_none() =>
        {
            d
        }
        _ => v,
    }
}

/// 解析注册成功响应:`(token, username)`。
pub fn parse_register_response(
    v: &Value,
    fallback_name: &str,
) -> Result<(String, String), HappyError> {
    let v = unwrap_data(v);
    let token = str_field(v, "token")?;
    let name = v["username"].as_str().unwrap_or(fallback_name).to_string();
    Ok((token, name))
}

pub fn parse_captcha(v: &Value) -> Result<(String, String), HappyError> {
    let v = unwrap_data(v);
    Ok((str_field(v, "id")?, str_field(v, "svg")?))
}

/// 取验证码:`(id, svg)`。
pub async fn fetch_captcha(server: &str) -> Result<(String, String), HappyError> {
    let v = Http::new(server, None)
        .get_json("/v1/login/captcha")
        .await?;
    parse_captcha(&v)
}

/// 注册新账号(随机 masterSecret)。先核验验证码拿 ticket(失败直接返回,不做派生),
/// 再派生并提交。成功即已登录(返回 token)。
pub async fn register(
    server: &str,
    username: &str,
    password: &str,
    captcha: &Captcha,
    device: &DeviceInfo,
) -> Result<LoginOutcome, HappyError> {
    register_with_email(server, username, password, captcha, device, None).await
}

/// Mailbox proof is purpose-bound and mandatory on email-auth servers.
pub async fn register_with_email(
    server: &str,
    username: &str,
    password: &str,
    captcha: &Captcha,
    device: &DeviceInfo,
    email: Option<(&str, &str, &str)>,
) -> Result<LoginOutcome, HappyError> {
    validate_username(username)?;
    if email.is_some() {
        validate_new_password(password)?;
    }
    if password.is_empty() {
        return Err(HappyError::Usage("密码不能为空".into()));
    }
    let ticket = verify_captcha(server, captcha, CaptchaScene::Register).await?;
    let http = Http::new(server, None);
    let master: [u8; 32] = rand::random();
    let salt: [u8; SALT_LEN] = rand::random();
    let (auth, wrap) =
        derive_blocking(password.to_string(), salt.to_vec(), DEFAULT_ITERATIONS).await?;
    let mut body = register_body(
        username,
        &salt,
        DEFAULT_ITERATIONS,
        &auth,
        &wrap_secret(&wrap, &master),
        &master,
        &ticket,
        device,
    );
    if let Some((address, challenge, code)) = email {
        body["email"] = json!(address.trim());
        body["emailChallengeId"] = json!(challenge);
        body["emailCode"] = json!(code.trim());
    }
    let v = http.post_json("/v1/login/register", &body).await?;
    let (token, name) = parse_register_response(&v, username)?;
    Ok(finish(server, &token, name, &master))
}

/// 密码已通过但账号开了两步验证:待提交 TOTP。
#[derive(Debug, Clone)]
pub struct TwoFactorPending {
    pub challenge: String,
    pub username: String,
    pub wrap_key: [u8; 32],
}

#[derive(Debug, Clone)]
pub enum LoginStep {
    Done(LoginOutcome),
    TwoFactor(TwoFactorPending),
}

/// 若错误是 `401 2fa_required`,取出 challenge。
pub fn two_factor_challenge(e: &HappyError) -> Option<String> {
    match e {
        HappyError::Api {
            code: Some(c),
            data,
            ..
        } if c == "2fa_required" => data["challenge"].as_str().map(str::to_string),
        _ => None,
    }
}

/// 登录已有账号:先核验验证码拿 ticket(失败直接返回,不做 PBKDF2),再取 salt、派生、提交。
/// 开了两步验证时返回 [`LoginStep::TwoFactor`]。
pub async fn login(
    server: &str,
    username: &str,
    password: &str,
    captcha: &Captcha,
    device: &DeviceInfo,
) -> Result<LoginStep, HappyError> {
    validate_username(username)?;
    let ticket = verify_captcha(server, captcha, CaptchaScene::Login).await?;
    let http = Http::new(server, None);
    let s = http
        .post_json("/v1/login/salt", &json!({"username": username}))
        .await?;
    let (salt, iterations) = parse_salt(&s)?;
    let (auth, wrap) = derive_blocking(password.to_string(), salt, iterations).await?;
    match http
        .post_json(
            "/v1/login/login",
            &login_body(username, &auth, &ticket, device),
        )
        .await
    {
        Ok(v) => Ok(LoginStep::Done(
            complete_login_with_recovery(server, username, &wrap, &v).await?,
        )),
        Err(e) => match two_factor_challenge(&e) {
            Some(challenge) => Ok(LoginStep::TwoFactor(TwoFactorPending {
                challenge,
                username: username.to_string(),
                wrap_key: wrap,
            })),
            None => Err(e),
        },
    }
}

/// 提交两步验证码完成登录。
pub async fn login_2fa(
    server: &str,
    pending: &TwoFactorPending,
    totp_code: &str,
) -> Result<LoginOutcome, HappyError> {
    let v = Http::new(server, None)
        .post_json(
            "/v1/login/2fa",
            &json!({"challenge": pending.challenge, "totpCode": totp_code.trim()}),
        )
        .await?;
    complete_login_with_recovery(server, &pending.username, &pending.wrap_key, &v).await
}

/// 登录完成。电脑端不再把 master 上传给服务器(恢复靠用户本地保管的恢复码)。
async fn complete_login_with_recovery(
    server: &str,
    username: &str,
    wrap: &[u8; 32],
    v: &Value,
) -> Result<LoginOutcome, HappyError> {
    complete_login(server, username, wrap, v)
}

/// 登录成功响应(`/login` 或 `/2fa`)→ 解开 masterSecret,产出凭据。
pub fn complete_login(
    server: &str,
    username: &str,
    wrap: &[u8; 32],
    v: &Value,
) -> Result<LoginOutcome, HappyError> {
    let v = unwrap_data(v);
    let token = str_field(v, "token")?;
    let master = unwrap_secret(wrap, &str_field(v, "wrappedSecret")?)?;
    if let Some(pk) = v["publicKey"].as_str() {
        let expect = SigningKey::from_bytes(&master).verifying_key().to_bytes();
        if crypto::unb64(pk)? != expect {
            return Err(HappyError::Usage("服务器返回的公钥与账号密钥不匹配".into()));
        }
    }
    let name = v["username"].as_str().unwrap_or(username).to_string();
    Ok(finish(server, &token, name, &master))
}

/// 改密码的纯逻辑:用旧 wrapKey 解开 master,再按新 salt/新密码重新派生并包装。
/// 返回 `(newAuthKey, newWrappedSecret)`。
pub fn rewrap_for_new_password(
    old_wrap: &[u8; 32],
    old_wrapped_b64: &str,
    new_password: &str,
    new_salt: &[u8],
    new_iterations: u32,
) -> Result<([u8; 32], String), HappyError> {
    let master = unwrap_secret(old_wrap, old_wrapped_b64)?;
    let (new_auth, new_wrap) = derive_keys(new_password, new_salt, new_iterations);
    Ok((new_auth, wrap_secret(&new_wrap, &master)))
}

/// 修改密码,返回服务器签发的新 token(其他设备全部下线)。
pub async fn change_password(
    server: &str,
    token: &str,
    username: &str,
    old_password: &str,
    new_password: &str,
) -> Result<String, HappyError> {
    change_password_with_email(server, token, username, old_password, new_password, None).await
}

/// 用登录密码在本地解出 master,仅用于本地展示恢复码。master 不上传、不落盘;
/// 调用方用完应清零。
pub async fn recovery_code_with_password(
    server: &str,
    token: &str,
    username: &str,
    password: &str,
) -> Result<String, HappyError> {
    let http = Http::new(server, Some(token));
    let s = http
        .post_json("/v1/login/salt", &json!({"username": username}))
        .await?;
    let (salt, iterations) = parse_salt(&s)?;
    let (auth, _) = derive_blocking(password.to_string(), salt, iterations).await?;
    let secret = http
        .post_json("/v1/login/secret", &json!({"authKey": crypto::b64(&auth)}))
        .await?;
    let secret = unwrap_data(&secret);
    let (sec_salt, sec_iter) = parse_salt(secret)?;
    let wrapped = str_field(secret, "wrappedSecret")?;
    let (_, wrap) = derive_blocking(password.to_string(), sec_salt, sec_iter).await?;
    let mut master = unwrap_secret(&wrap, &wrapped)?;
    let code = crypto::recovery_code(&master);
    master.fill(0);
    Ok(code)
}

pub async fn change_password_with_email(
    server: &str,
    token: &str,
    username: &str,
    old_password: &str,
    new_password: &str,
    proof: Option<(&str, &str)>,
) -> Result<String, HappyError> {
    if proof.is_some() {
        validate_new_password(new_password)?;
    }
    if new_password.is_empty() {
        return Err(HappyError::Usage("密码不能为空".into()));
    }
    let http = Http::new(server, Some(token));
    let s = http
        .post_json("/v1/login/salt", &json!({"username": username}))
        .await?;
    let (salt, iterations) = parse_salt(&s)?;
    let (old_auth, _) = derive_blocking(old_password.to_string(), salt, iterations).await?;
    let secret = http
        .post_json(
            "/v1/login/secret",
            &json!({"authKey": crypto::b64(&old_auth)}),
        )
        .await?;
    let secret = unwrap_data(&secret);
    // 以 /secret 返回的 salt/iterations 为准派生旧 wrapKey。
    let (sec_salt, sec_iter) = parse_salt(secret)?;
    let wrapped = str_field(secret, "wrappedSecret")?;
    let (_, old_wrap) = derive_blocking(old_password.to_string(), sec_salt, sec_iter).await?;
    let new_salt: [u8; SALT_LEN] = rand::random();
    let np = new_password.to_string();
    let (new_auth, new_wrapped) = tokio::task::spawn_blocking(move || {
        rewrap_for_new_password(&old_wrap, &wrapped, &np, &new_salt, DEFAULT_ITERATIONS)
    })
    .await
    .map_err(|e| HappyError::Usage(format!("派生任务失败: {e}")))??;
    let mut body = json!({
        "authKey": crypto::b64(&old_auth),
        "newSalt": crypto::b64(&new_salt),
        "newIterations": DEFAULT_ITERATIONS,
        "newAuthKey": crypto::b64(&new_auth),
        "newWrappedSecret": new_wrapped,
    });
    if let Some((challenge, code)) = proof {
        body["emailChallengeId"] = json!(challenge);
        body["emailCode"] = json!(code.trim());
    }
    let v = http.post_json("/v1/login/password", &body).await?;
    str_field(unwrap_data(&v), "token")
}

/// Reset wraps the original data key on the server; never replaces conversation keys.
pub async fn reset_password_email(
    server: &str,
    email: &str,
    password: &str,
    challenge: &str,
    code: &str,
) -> Result<(), HappyError> {
    validate_new_password(password)?;
    let http = Http::new(server, None);
    let config = http.get_json("/v1/login/email/key").await?;
    let pk: [u8; 32] = crypto::unb64(&str_field(unwrap_data(&config), "publicKey")?)?
        .try_into()
        .map_err(|_| HappyError::Usage("Invalid email recovery key".into()))?;
    let encrypted = crypto::box_encrypt(&crypto_box::PublicKey::from(pk), password.as_bytes());
    http.post_json("/v1/login/email/reset-password", &json!({"email":email.trim(),"emailChallengeId":challenge,"emailCode":code.trim(),"encryptedPassword":crypto::b64(&encrypted)})).await?;
    Ok(())
}

/// 错误 code → 前端 i18n key。没有 code 时按 HTTP 状态回退。
pub fn error_message_key(status: u16, code: Option<&str>) -> &'static str {
    match code {
        Some("email_invalid") => "emailAuth.invalidEmail",
        Some("email_code_invalid") => "emailAuth.invalidCode",
        Some("email_taken") => "emailAuth.emailTaken",
        Some("email_binding_required" | "email_verification_required") => "emailAuth.verifyFirst",
        Some("email_unavailable") => "emailAuth.unavailable",
        Some("email_send_failed") => "emailAuth.sendFailed",
        Some("email_rate_limited" | "email_busy") => "emailAuth.rateLimited",
        Some("password_invalid") => "emailAuth.passwordRules",
        Some("captcha_invalid") => "gui.account.err.captchaInvalid",
        Some("username_taken") => "gui.account.err.usernameTaken",
        Some("registration_disabled") => "gui.account.err.registrationDisabled",
        Some("invalid_input") => "gui.account.err.invalidInput",
        Some("invalid_credentials") => "gui.account.err.invalidCredentials",
        Some("account_disabled") => "gui.account.err.accountDisabled",
        Some("account_banned") => "gui.account.err.accountBanned",
        Some("too_many_attempts") => "gui.account.err.tooManyAttempts",
        Some("totp_invalid") => "gui.account.err.totpInvalid",
        Some("challenge_expired") => "gui.account.err.challengeExpired",
        _ => match status {
            401 => "gui.account.invalidCredentials",
            403 => "gui.account.forbidden",
            409 => "gui.account.usernameTaken",
            422 => "gui.account.invalidInput",
            429 => "gui.account.err.tooManyAttempts",
            _ => "gui.account.failed",
        },
    }
}

/// 已登录接口返回 401 且不是"密码/验证码错"这类业务 401 = 令牌失效。
pub fn is_session_expired(e: &HappyError) -> bool {
    match e {
        HappyError::TokenRejected => true,
        HappyError::Api {
            status: 401, code, ..
        } => !matches!(
            code.as_deref(),
            Some("invalid_credentials" | "totp_invalid" | "2fa_required" | "challenge_expired")
        ),
        _ => false,
    }
}

/// 设备 id 文件(与凭据同目录)。独立于 account.json:退出登录会删后者,但 deviceId 不能变。
pub fn device_path() -> Option<PathBuf> {
    Credentials::default_path().map(|p| p.with_file_name("device.json"))
}

fn is_valid_device_id(id: &str) -> bool {
    (16..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn new_device_id() -> String {
    let b: [u8; 16] = rand::random();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 读取 `path` 里的 deviceId;不存在或不合法就生成并写回。写失败时仍返回新 id。
pub fn device_id_at(path: &std::path::Path) -> String {
    if let Some(id) = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["deviceId"].as_str().map(str::to_string))
        .filter(|id| is_valid_device_id(id))
    {
        return id;
    }
    let id = new_device_id();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(&json!({"deviceId": id})) {
        let _ = std::fs::write(path, bytes);
    }
    id
}

pub fn device_id() -> String {
    match device_path() {
        Some(p) => device_id_at(&p),
        None => new_device_id(),
    }
}

fn parse_salt(v: &Value) -> Result<(Vec<u8>, u32), HappyError> {
    let salt = crypto::unb64(&str_field(v, "salt")?)?;
    let iterations = v["iterations"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| HappyError::Http("响应缺少 iterations".into()))?;
    if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&iterations) {
        return Err(HappyError::Usage(format!(
            "服务器给出的迭代次数不合理: {iterations}"
        )));
    }
    if salt.is_empty() {
        return Err(HappyError::Http("salt 为空".into()));
    }
    Ok((salt, iterations))
}

/// 登录用户名的记录文件(与凭据同目录)。凭据本身不含用户名。
pub fn account_path() -> Option<PathBuf> {
    Credentials::default_path().map(|p| p.with_file_name("account.json"))
}

pub fn save_username(username: &str) -> Result<(), HappyError> {
    let path =
        account_path().ok_or_else(|| HappyError::Credentials("找不到用户数据目录".into()))?;
    std::fs::write(path, serde_json::to_vec(&json!({"username": username}))?)
        .map_err(|e| HappyError::Credentials(e.to_string()))
}

pub fn load_username() -> Option<String> {
    let bytes = std::fs::read(account_path()?).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()?["username"]
        .as_str()
        .map(str::to_string)
}

pub fn clear_username() {
    if let Some(p) = account_path() {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_password_policy_and_email_errors_match_recovery() {
        for password in [
            "NewPassword1".to_string(),
            format!("{}1", "a".repeat(63)),
            "中文Password1".to_string(),
        ] {
            assert!(validate_new_password(&password).is_ok());
        }
        for password in [
            "short1".to_string(),
            "abcdefgh".to_string(),
            "12345678".to_string(),
            "abc def1".to_string(),
            "abcdefg1\u{a0}".to_string(),
            "abcdefg1\u{feff}".to_string(),
            format!("{}1", "a".repeat(64)),
        ] {
            assert!(validate_new_password(&password).is_err());
        }
        assert_eq!(
            error_message_key(409, Some("email_taken")),
            "emailAuth.emailTaken"
        );
        assert_eq!(
            error_message_key(503, Some("email_unavailable")),
            "emailAuth.unavailable"
        );
        assert_eq!(
            error_message_key(422, Some("email_code_invalid")),
            "emailAuth.invalidCode"
        );
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn pbkdf2_known_vector() {
        // PBKDF2-HMAC-SHA256("password","salt",1) 前 32 字节 = authKey。
        let (auth, _) = derive_keys("password", b"salt", 1);
        assert_eq!(
            hex(&auth),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
    }

    #[test]
    fn derive_is_deterministic_and_splits() {
        let (a1, w1) = derive_keys("pw", &[1u8; 16], 1000);
        let (a2, w2) = derive_keys("pw", &[1u8; 16], 1000);
        assert_eq!((a1, w1), (a2, w2));
        assert_ne!(a1, w1);
        assert_ne!(derive_keys("pw2", &[1u8; 16], 1000).0, a1);
    }

    #[test]
    fn wrap_unwrap_roundtrip() {
        let wrap = [5u8; 32];
        let master = [9u8; 32];
        let s = wrap_secret_with_nonce(&wrap, &[3u8; 12], &master);
        let raw = crypto::unb64(&s).unwrap();
        assert_eq!(raw.len(), 12 + 32 + 16);
        assert_eq!(&raw[..12], &[3u8; 12]);
        assert_eq!(unwrap_secret(&wrap, &s).unwrap(), master);
        assert!(unwrap_secret(&[6u8; 32], &s).is_err());
        assert!(unwrap_secret(&wrap, "AAAA").is_err());
        let mut bad = raw.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(unwrap_secret(&wrap, &crypto::b64(&bad)).is_err());
    }

    #[test]
    fn hmac_sha512_rfc4231_case2() {
        assert_eq!(
            hex(&hmac_sha512(b"Jefe", b"what do ya want for nothing?")),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );
    }

    #[test]
    fn derive_key_matches_kotlin_steps() {
        // 手工按 Kotlin 步骤展开,与 derive_key 对照。
        let master = [7u8; 32];
        let root = hmac_sha512(b"Happy EnCoder Master Seed", &master);
        let mut data = vec![0u8];
        data.extend_from_slice(b"content");
        let child = hmac_sha512(&root[32..], &data);
        assert_eq!(
            derive_key(&master, "Happy EnCoder", &["content"]).as_slice(),
            &child[..32]
        );
        // 不同 usage / path 结果不同
        assert_ne!(
            derive_key(&master, "Happy Coder", &["content"]),
            derive_key(&master, "Happy EnCoder", &["content"])
        );
    }

    #[test]
    fn content_public_key_steps_and_pinned_vector() {
        let master: [u8; 32] = core::array::from_fn(|i| i as u8);
        let seed = derive_key(&master, "Happy EnCoder", &["content"]);
        // boxSeedKeypair:sk = SHA-512(seed)[0..32],pk = X25519 基点乘。
        let sk = Sha512::digest(seed);
        let expect = *SecretKey::from(<[u8; 32]>::try_from(&sk[..32]).unwrap())
            .public_key()
            .as_bytes();
        assert_eq!(content_public_key(&master), expect);
        // 固定向量(本实现产出并固定,用于防回归;逐步对照见模块注释)。
        assert_eq!(hex(&content_public_key(&master)), PINNED_CONTENT_PUB);
    }

    const PINNED_CONTENT_PUB: &str =
        "241af979415ad6dbc99d93af8c2babf288cf96084ad6e8fe7072ed4e229d445b";

    fn unhex(h: &str) -> [u8; 32] {
        let v: Vec<u8> = (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            .collect();
        v.try_into().unwrap()
    }

    #[test]
    fn content_public_key_matches_happy_ts_vectors() {
        // 来自 poemandroid/happy-crypto/src/test/resources/happy-ts-vectors.json 的 accountEncryption
        // (Kotlin 测试 TsVectorsTest 用同一批向量断言 contentPublicKey)。
        for (m, p) in [
            (
                "4d197f2459c536aeaa4a8914ca25aeabe285b378de4d1968c0db52d38e7bc4a5",
                "dca01cc896bc4e08b3f51c3003e94103c2844f029a1e2982b662c9a0a56aca3e",
            ),
            (
                "39925159c988fdca46965cfe2217056dfd00ba3407f2aabba97fd98ffb23ebe4",
                "d955f4c5840c9b0c82f11c6f19a8e78dc1fe89731a095f015800a9073cfdfa00",
            ),
        ] {
            assert_eq!(hex(&content_public_key(&unhex(m))), p);
        }
    }

    #[test]
    fn auth_challenge_verifies() {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let master = [11u8; 32];
        let (pk, ch, sig) = auth_challenge(&master);
        let pk: [u8; 32] = crypto::unb64(&pk).unwrap().try_into().unwrap();
        let sig: [u8; 64] = crypto::unb64(&sig).unwrap().try_into().unwrap();
        let ch = crypto::unb64(&ch).unwrap();
        assert_eq!(ch.len(), 32);
        VerifyingKey::from_bytes(&pk)
            .unwrap()
            .verify(&ch, &Signature::from_bytes(&sig))
            .unwrap();
    }

    #[test]
    fn username_rules() {
        assert!(validate_username("abc").is_ok());
        assert!(validate_username("A_b.c-9").is_ok());
        assert!(validate_username("ab").is_err());
        assert!(validate_username(&"a".repeat(33)).is_err());
        assert!(validate_username("a b c").is_err());
        assert!(validate_username("中文名字").is_err());
    }

    #[test]
    fn parse_salt_bounds() {
        let ok = json!({"salt": crypto::b64(&[1u8; 16]), "iterations": 210000});
        assert_eq!(parse_salt(&ok).unwrap().1, 210000);
        assert!(parse_salt(&json!({"salt": crypto::b64(&[1u8; 16]), "iterations": 1})).is_err());
        assert!(parse_salt(&json!({"salt": "x"})).is_err());
    }

    fn test_device() -> DeviceInfo {
        DeviceInfo {
            id: "dev0123456789abcdef".into(),
            name: "PC-1".into(),
            platform: "windows".into(),
            os_name: None,
            os_version: None,
            app_version: None,
            user_agent: None,
            mac: None,
        }
    }

    fn test_captcha() -> Captcha {
        Captcha {
            id: "cid".into(),
            code: "AB12".into(),
        }
    }

    #[test]
    fn verify_body_has_id_code_scene() {
        let b = verify_body(&test_captcha(), CaptchaScene::Login);
        assert_eq!(b, json!({"id": "cid", "code": "AB12", "scene": "login"}));
        assert_eq!(
            verify_body(&test_captcha(), CaptchaScene::Register)["scene"],
            "register"
        );
    }

    #[test]
    fn parses_ticket() {
        assert_eq!(
            parse_ticket(&json!({"ticket": "tk", "expiresIn": 300})).unwrap(),
            "tk"
        );
        assert!(parse_ticket(&json!({"expiresIn": 300})).is_err());
    }

    #[test]
    fn login_body_has_ticket_and_device() {
        let b = login_body("alice", &[1u8; 32], "tk1", &test_device());
        assert_eq!(b["username"], "alice");
        assert_eq!(b["authKey"], crypto::b64(&[1u8; 32]));
        assert_eq!(b["captchaTicket"], "tk1");
        assert!(b.get("captchaId").is_none());
        assert!(b.get("captchaCode").is_none());
        assert_eq!(b["deviceId"], "dev0123456789abcdef");
        assert_eq!(b["deviceName"], "PC-1");
        assert_eq!(b["platform"], "windows");
    }

    #[test]
    fn register_body_has_all_fields() {
        let master = [4u8; 32];
        let b = register_body(
            "alice",
            &[2u8; 16],
            210000,
            &[1u8; 32],
            "wrapped",
            &master,
            "tk1",
            &test_device(),
        );
        for k in [
            "username",
            "salt",
            "iterations",
            "authKey",
            "wrappedSecret",
            "publicKey",
            "challenge",
            "signature",
            "captchaTicket",
            "deviceId",
            "deviceName",
            "platform",
        ] {
            assert!(!b[k].is_null(), "missing {k}");
        }
        assert!(b.get("captchaId").is_none() && b.get("captchaCode").is_none());
        assert_eq!(b["iterations"], 210000);
        assert_eq!(b["captchaTicket"], "tk1");
        assert_eq!(b["platform"], "windows");
    }

    #[test]
    fn parses_register_response() {
        let (t, n) = parse_register_response(
            &json!({"token": "tk", "username": "alice", "deviceId": "d"}),
            "x",
        )
        .unwrap();
        assert_eq!((t.as_str(), n.as_str()), ("tk", "alice"));
        let (t, n) = parse_register_response(&json!({"data": {"token": "tk2"}}), "bob").unwrap();
        assert_eq!((t.as_str(), n.as_str()), ("tk2", "bob"));
        assert!(parse_register_response(&json!({"username": "a"}), "a").is_err());
    }

    #[test]
    fn parses_captcha() {
        let (id, svg) =
            parse_captcha(&json!({"id": "i", "svg": "<svg/>", "expiresIn": 300})).unwrap();
        assert_eq!((id.as_str(), svg.as_str()), ("i", "<svg/>"));
        assert!(parse_captcha(&json!({"id": "i"})).is_err());
    }

    #[test]
    fn detects_two_factor_challenge() {
        let e = crate::http::api_error(
            401,
            r#"{"error":"2fa","code":"2fa_required","challenge":"ch1"}"#,
        );
        assert_eq!(two_factor_challenge(&e).as_deref(), Some("ch1"));
        let e = crate::http::api_error(401, r#"{"error":"bad","code":"invalid_credentials"}"#);
        assert_eq!(two_factor_challenge(&e), None);
    }

    #[test]
    fn complete_login_unwraps_master() {
        let master = [8u8; 32];
        let (_, wrap) = derive_keys("pw", &[1u8; 16], 1000);
        let pk = crypto::b64(&SigningKey::from_bytes(&master).verifying_key().to_bytes());
        let v = json!({"token": "tk", "username": "alice", "publicKey": pk, "wrappedSecret": wrap_secret(&wrap, &master)});
        let out = complete_login("http://s/", "alice", &wrap, &v).unwrap();
        assert_eq!(out.username, "alice");
        assert_eq!(out.credentials.token, "tk");
        assert_eq!(
            out.credentials.content_public_key,
            crypto::b64(&content_public_key(&master))
        );
        let mut bad = v.clone();
        bad["publicKey"] = json!(crypto::b64(&[0u8; 32]));
        assert!(complete_login("http://s", "alice", &wrap, &bad).is_err());
    }

    #[test]
    fn change_password_rewrap_keeps_master() {
        let master = [13u8; 32];
        let (_, old_wrap) = derive_keys("old-pw", &[1u8; 16], 1000);
        let wrapped = wrap_secret(&old_wrap, &master);
        let new_salt = [9u8; 16];
        let (new_auth, new_wrapped) =
            rewrap_for_new_password(&old_wrap, &wrapped, "new-pw", &new_salt, 1000).unwrap();
        let (a2, new_wrap) = derive_keys("new-pw", &new_salt, 1000);
        assert_eq!(new_auth, a2);
        assert_eq!(unwrap_secret(&new_wrap, &new_wrapped).unwrap(), master);
        assert!(unwrap_secret(&old_wrap, &new_wrapped).is_err());
        assert!(rewrap_for_new_password(&[0u8; 32], &wrapped, "new-pw", &new_salt, 1000).is_err());
    }

    #[test]
    fn device_id_is_persistent_and_valid() {
        let dir =
            std::env::temp_dir().join(format!("poem-device-test-{}", crate::envelope::new_id()));
        let path = dir.join("device.json");
        let a = device_id_at(&path);
        assert!(is_valid_device_id(&a));
        assert_eq!(device_id_at(&path), a);
        assert_eq!(device_id_at(&path), a);
        std::fs::write(&path, b"{\"deviceId\":\"x\"}").unwrap();
        assert!(is_valid_device_id(&device_id_at(&path)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sync_key_fixed_vector_and_finish_stores_it() {
        let master = [7u8; 32];
        assert_eq!(
            crypto::b64(&sync_key(&master)),
            "d6U4U8WFWnSlxcs8crZf7PSOkFttv2g9ErqkfPu2FoA="
        );
        let out = finish("http://x", "t", "u".into(), &master);
        assert_eq!(
            out.credentials.sync_key.as_deref(),
            Some("d6U4U8WFWnSlxcs8crZf7PSOkFttv2g9ErqkfPu2FoA=")
        );
        assert_eq!(out.credentials.sync_key_bytes(), Some(sync_key(&master)));
    }

    #[test]
    fn error_codes_map_to_keys_and_expiry() {
        assert_eq!(
            error_message_key(422, Some("captcha_invalid")),
            "gui.account.err.captchaInvalid"
        );
        assert_eq!(
            error_message_key(409, Some("username_taken")),
            "gui.account.err.usernameTaken"
        );
        assert_eq!(
            error_message_key(403, Some("registration_disabled")),
            "gui.account.err.registrationDisabled"
        );
        assert_eq!(error_message_key(409, None), "gui.account.usernameTaken");
        assert_eq!(error_message_key(500, None), "gui.account.failed");
        let expired = crate::http::api_error(401, r#"{"error":"unauthorized"}"#);
        assert!(is_session_expired(&expired));
        let bad_pw = crate::http::api_error(401, r#"{"error":"x","code":"invalid_credentials"}"#);
        assert!(!is_session_expired(&bad_pw));
        assert!(!is_session_expired(&crate::http::api_error(403, "{}")));
        assert!(is_session_expired(&HappyError::TokenRejected));
    }

    /// 极简 HTTP 桩:按顺序回复 `responses`,记录每个请求的 `(path, body)`。
    async fn mock_server(
        responses: Vec<(u16, String)>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log2 = log.clone();
        tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, content_len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break (0, 0);
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        break (pos + 4, len);
                    }
                };
                while buf.len() < head_end + content_len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end.min(buf.len())]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let req_body = serde_json::from_slice::<Value>(&buf[head_end.min(buf.len())..])
                    .unwrap_or(Value::Null);
                log2.lock().unwrap().push((path, req_body));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        (url, log)
    }

    #[tokio::test]
    async fn login_never_uploads_master_even_if_server_advertises_recovery() {
        let master = [7u8; 32];
        let wrap = [8u8; 32];
        let response = json!({"token":"token", "username":"alice", "wrappedSecret":wrap_secret(&wrap, &master),
            "publicKey":crypto::b64(&SigningKey::from_bytes(&master).verifying_key().to_bytes()),
            "recoverySupported":true, "recoveryReady":false});
        let (url, log) = mock_server(vec![]).await;
        let outcome = complete_login_with_recovery(&url, "alice", &wrap, &response)
            .await
            .unwrap();
        assert_eq!(
            outcome.credentials.content_public_key,
            finish(&url, "token", "alice".into(), &master)
                .credentials
                .content_public_key
        );
        assert_eq!(
            outcome.credentials.sync_key_bytes(),
            Some(sync_key(&master))
        );
        assert!(
            log.lock().unwrap().is_empty(),
            "登录完成后不得再向服务器发任何请求"
        );
    }

    #[tokio::test]
    async fn login_verify_failure_sends_no_further_requests() {
        let (url, log) = mock_server(vec![(
            422,
            r#"{"error":"bad","code":"captcha_invalid"}"#.into(),
        )])
        .await;
        let err = login(&url, "alice", "pw", &test_captcha(), &test_device())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, HappyError::Api { status: 422, code: Some(c), .. } if c == "captcha_invalid")
        );
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1, "只应有 verify 一个请求: {log:?}");
        assert_eq!(log[0].0, "/v1/login/captcha/verify");
        assert_eq!(
            log[0].1,
            json!({"id": "cid", "code": "AB12", "scene": "login"})
        );
    }

    #[tokio::test]
    async fn register_verify_failure_sends_no_further_requests() {
        let (url, log) = mock_server(vec![(
            422,
            r#"{"error":"bad","code":"captcha_invalid"}"#.into(),
        )])
        .await;
        let err = register(&url, "alice", "pw", &test_captcha(), &test_device())
            .await
            .unwrap_err();
        assert!(matches!(&err, HappyError::Api { code: Some(c), .. } if c == "captcha_invalid"));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].1["scene"], "register");
    }

    #[tokio::test]
    async fn login_sends_ticket_after_verify() {
        let salt = format!(
            r#"{{"salt":"{}","iterations":100000}}"#,
            crypto::b64(&[1u8; 16])
        );
        let (url, log) = mock_server(vec![
            (200, r#"{"ticket":"tk-1","expiresIn":300}"#.into()),
            (200, salt),
            (
                401,
                r#"{"error":"bad","code":"invalid_credentials"}"#.into(),
            ),
        ])
        .await;
        let err = login(&url, "alice", "pw", &test_captcha(), &test_device())
            .await
            .unwrap_err();
        assert!(matches!(&err, HappyError::Api { status: 401, .. }));
        let log = log.lock().unwrap();
        let paths: Vec<&str> = log.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/v1/login/captcha/verify",
                "/v1/login/salt",
                "/v1/login/login"
            ]
        );
        let body = &log[2].1;
        assert_eq!(body["captchaTicket"], "tk-1");
        assert!(body.get("captchaId").is_none() && body.get("captchaCode").is_none());
    }

    #[tokio::test]
    async fn register_sends_ticket_after_verify() {
        let (url, log) = mock_server(vec![
            (200, r#"{"ticket":"tk-2","expiresIn":300}"#.into()),
            (409, r#"{"error":"taken","code":"username_taken"}"#.into()),
        ])
        .await;
        let err = register(&url, "alice", "pw", &test_captcha(), &test_device())
            .await
            .unwrap_err();
        assert!(matches!(&err, HappyError::Api { status: 409, .. }));
        let log = log.lock().unwrap();
        assert_eq!(log[1].0, "/v1/login/register");
        assert_eq!(log[1].1["captchaTicket"], "tk-2");
        assert!(log[1].1.get("captchaId").is_none() && log[1].1.get("captchaCode").is_none());
    }

    #[test]
    fn error_body_parsing() {
        assert_eq!(
            crate::http::error_message(r#"{"error":"invalid credentials"}"#),
            "invalid credentials"
        );
        assert_eq!(crate::http::error_message("oops"), "oops");
    }
}
