//! 模型供应商同步(电脑 → 手机),协议见 `MODEL_SYNC_PROTOCOL.md`。
//!
//! KV 键 `sync:models:v1`,值 = `base64(0x00 || nonce(12) || AES-256-GCM(syncKey, JSON))`,
//! 与 `crypto::encrypt/decrypt`、手机 `PayloadCipher` 同一格式。
//! 安全:payload 含 API Key,本模块不写任何日志,错误信息里也不带明文。

use crate::{HappyError, crypto, http::Http, login};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const KV_KEY: &str = "sync:models:v1";
/// KV 单条上限按 1MB 处理(value 为 base64 字符串的长度)。
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;
const MAX_ATTEMPTS: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncProfile {
    pub id: String,
    pub name: String,
    /// `openai-compat | anthropic | gemini | openai-responses`
    pub kind: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    #[serde(default)]
    pub models: Vec<String>,
    /// 其余字段(调参、价格、代理、model_settings、purpose…)原样保留,未知内容不丢。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPayload {
    pub v: u32,
    pub updated_at: u64,
    pub device: String,
    #[serde(default)]
    pub active_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<SyncProfile>,
}

impl SyncPayload {
    pub fn new(
        device: &str,
        active_profile_id: Option<String>,
        profiles: Vec<SyncProfile>,
    ) -> Self {
        let updated_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            v: 1,
            updated_at,
            device: device.to_string(),
            active_profile_id,
            profiles,
        }
    }
}

/// 加密为 KV value(base64)。
pub fn encrypt_payload(sync_key: &[u8; 32], payload: &SyncPayload) -> Result<String, HappyError> {
    let value = serde_json::to_value(payload)?;
    Ok(crypto::b64(&crypto::encrypt(sync_key, &value)))
}

/// 解密 KV value;密钥不对/被篡改/结构不符都返回错误。
pub fn decrypt_payload(sync_key: &[u8; 32], encoded: &str) -> Result<SyncPayload, HappyError> {
    let bytes = crypto::unb64(encoded.trim())?;
    let value = crypto::decrypt(sync_key, &bytes).ok_or_else(|| {
        HappyError::Credentials("同步数据解密失败(密钥不匹配或数据被篡改)".into())
    })?;
    Ok(serde_json::from_value(value)?)
}

/// 从 base64 的 `Credentials.sync_key` 解出密钥。
pub fn parse_sync_key(b64: &str) -> Result<[u8; 32], HappyError> {
    crypto::unb64(b64)?
        .try_into()
        .map_err(|_| HappyError::Credentials("sync_key 长度不是 32".into()))
}

/// 由账号主密钥算同步密钥(便于联调)。
pub fn derive_sync_key(master: &[u8; 32]) -> [u8; 32] {
    login::sync_key(master)
}

fn map_err(e: HappyError) -> HappyError {
    if login::is_session_expired(&e) {
        HappyError::TokenRejected
    } else {
        e
    }
}

/// 读当前版本;不存在返回 -1。
async fn current_version(http: &Http) -> Result<i64, HappyError> {
    match http.get_json(&format!("/v1/kv/{KV_KEY}")).await {
        Ok(v) => Ok(v["version"].as_i64().unwrap_or(-1)),
        Err(HappyError::Api { status: 404, .. }) => Ok(-1),
        Err(e) => Err(map_err(e)),
    }
}

/// 推送一次全量同步内容。成功返回新版本号。
/// 乐观并发:409 时(优先用响应里的当前版本,否则重读)重试,最多 5 次。
pub async fn push(
    http: &Http,
    sync_key: &[u8; 32],
    payload: &SyncPayload,
) -> Result<i64, HappyError> {
    // 格式不合法的 Key 直接拒绝:不加密、不发起任何网络请求、不写盘。错误信息只带供应商 id 与原因,不带 Key。
    if let Some(bad) = payload
        .profiles
        .iter()
        .find(|p| !crate::key_rule::is_valid_api_key(&p.api_key))
    {
        return Err(HappyError::Usage(format!(
            "供应商 {} 的 API Key 格式不合法(需非空、不超过 512 位,且只能是 ASCII 可见字符,不含空格、中文或全角字符),已取消同步",
            bad.id
        )));
    }
    let value = encrypt_payload(sync_key, payload)?;
    if value.len() > MAX_VALUE_BYTES {
        return Err(HappyError::Usage(format!(
            "模型配置过大({} KB,上限 {} KB),请减少供应商或模型设置后重试",
            value.len() / 1024,
            MAX_VALUE_BYTES / 1024
        )));
    }
    let mut version = current_version(http).await?;
    for attempt in 0..MAX_ATTEMPTS {
        let body = json!({"mutations": [{"key": KV_KEY, "value": value, "version": version}]});
        match http.post_json("/v1/kv", &body).await {
            Ok(v) => {
                return Ok(v["results"][0]["version"].as_i64().unwrap_or(version + 1));
            }
            Err(HappyError::Api {
                status: 409, data, ..
            }) => {
                if attempt + 1 == MAX_ATTEMPTS {
                    break;
                }
                // 409 body: {success:false, errors:[{key,error,version}]};取不到就重读。
                version = match data["errors"][0]["version"].as_i64() {
                    Some(v) => v,
                    None => current_version(http).await?,
                };
            }
            Err(e) => return Err(map_err(e)),
        }
    }
    Err(HappyError::Http("模型同步版本冲突,重试 5 次仍失败".into()))
}

/// 拉取并解密(手机端行为的参照实现,也用于联调)。不存在返回 `None`。
pub async fn pull(http: &Http, sync_key: &[u8; 32]) -> Result<Option<SyncPayload>, HappyError> {
    match http.get_json(&format!("/v1/kv/{KV_KEY}")).await {
        Ok(v) => match v["value"].as_str() {
            Some(s) => decrypt_payload(sync_key, s).map(Some),
            None => Ok(None),
        },
        Err(HappyError::Api { status: 404, .. }) => Ok(None),
        Err(e) => Err(map_err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const KEY: [u8; 32] = [9; 32];

    fn sample() -> SyncPayload {
        let mut extra = Map::new();
        extra.insert("max_tokens".into(), json!(4096));
        extra.insert(
            "model_settings".into(),
            json!({"gpt-4o": {"temperature": 0.5}}),
        );
        extra.insert("futureField".into(), json!([1, 2]));
        SyncPayload {
            v: 1,
            updated_at: 1730000000000,
            device: "PC".into(),
            active_profile_id: Some("p1".into()),
            profiles: vec![SyncProfile {
                id: "p1".into(),
                name: "OpenAI".into(),
                kind: "openai-compat".into(),
                base_url: "https://api.example.com/v1".into(),
                api_key: "sk-test-0000".into(),
                model: "gpt-4o".into(),
                models: vec!["gpt-4o".into(), "gpt-4o-mini".into()],
                extra: Some(extra),
            }],
        }
    }

    #[test]
    fn roundtrip_and_extra_preserved() {
        let p = sample();
        let enc = encrypt_payload(&KEY, &p).unwrap();
        assert!(!enc.contains("sk-test"));
        assert_eq!(decrypt_payload(&KEY, &enc).unwrap(), p);
    }

    #[test]
    fn push_refuses_malformed_key_before_any_network_call() {
        let mut p = sample();
        p.profiles[0].api_key = "中文密钥".into();
        p.profiles[0].id = "bad-profile".into();
        // 指向不可达地址:若校验晚于网络请求,错误会是 Http 而不是 Usage。
        let http = Http::new("http://127.0.0.1:9", Some("t"));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        match rt.block_on(push(&http, &KEY, &p)) {
            Err(HappyError::Usage(msg)) => {
                assert!(!msg.contains("中文密钥"), "error must not echo the key");
                assert!(msg.contains("bad-profile"));
            }
            other => panic!("expected Usage refusal, got {other:?}"),
        }
    }

    #[test]
    fn wrong_key_and_tamper_fail() {
        let enc = encrypt_payload(&KEY, &sample()).unwrap();
        assert!(decrypt_payload(&[1; 32], &enc).is_err());
        let mut bytes = crypto::unb64(&enc).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert!(decrypt_payload(&KEY, &crypto::b64(&bytes)).is_err());
        assert!(decrypt_payload(&KEY, "not base64!!").is_err());
    }

    #[test]
    fn json_shape_uses_camel_case_keys() {
        let v = serde_json::to_value(sample()).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["updatedAt"], 1730000000000u64);
        assert_eq!(v["activeProfileId"], "p1");
        let p = &v["profiles"][0];
        assert_eq!(p["baseUrl"], "https://api.example.com/v1");
        assert_eq!(p["apiKey"], "sk-test-0000");
        assert_eq!(p["models"][1], "gpt-4o-mini");
        assert_eq!(p["extra"]["futureField"], json!([1, 2]));
        // extra 缺省时不输出该键
        let mut s = sample();
        s.profiles[0].extra = None;
        assert!(
            serde_json::to_value(s).unwrap()["profiles"][0]
                .get("extra")
                .is_none()
        );
    }

    #[test]
    fn oversize_payload_is_a_clear_error() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut p = sample();
        p.profiles[0]
            .extra
            .as_mut()
            .unwrap()
            .insert("blob".into(), json!("x".repeat(MAX_VALUE_BYTES)));
        // 不会发起网络请求(先于请求就报错),地址随便填。
        let http = Http::new("http://127.0.0.1:1", Some("t"));
        let err = rt.block_on(push(&http, &KEY, &p)).unwrap_err();
        assert!(
            matches!(&err, HappyError::Usage(m) if m.contains("过大")),
            "{err:?}"
        );
    }

    type Log = Arc<Mutex<Vec<(String, String, Value)>>>;

    /// 极简 HTTP 桩:按顺序回复,记录 `(method, path, body)`。
    async fn mock_server(responses: Vec<(u16, String)>) -> (String, Log) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log: Log = Arc::new(Mutex::new(Vec::new()));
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
                let mut it = head.split_whitespace();
                let method = it.next().unwrap_or("").to_string();
                let path = it.next().unwrap_or("").to_string();
                let req_body = serde_json::from_slice::<Value>(&buf[head_end.min(buf.len())..])
                    .unwrap_or(Value::Null);
                log2.lock().unwrap().push((method, path, req_body));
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
    async fn push_creates_with_version_minus_one() {
        let (url, log) = mock_server(vec![
            (404, r#"{"error":"Key not found"}"#.into()),
            (
                200,
                r#"{"success":true,"results":[{"key":"sync:models:v1","version":0}]}"#.into(),
            ),
        ])
        .await;
        let v = push(&Http::new(&url, Some("t")), &KEY, &sample())
            .await
            .unwrap();
        assert_eq!(v, 0);
        let log = log.lock().unwrap();
        assert_eq!(log[0].1, "/v1/kv/sync:models:v1");
        assert_eq!(log[1].0, "POST");
        assert_eq!(log[1].1, "/v1/kv");
        let m = &log[1].2["mutations"][0];
        assert_eq!(m["key"], "sync:models:v1");
        assert_eq!(m["version"], -1);
        assert_eq!(
            decrypt_payload(&KEY, m["value"].as_str().unwrap()).unwrap(),
            {
                let mut p = sample();
                p.updated_at = decrypt_payload(&KEY, m["value"].as_str().unwrap())
                    .unwrap()
                    .updated_at;
                p
            }
        );
    }

    #[tokio::test]
    async fn push_retries_on_409_then_succeeds() {
        let (url, log) = mock_server(vec![
            (200, r#"{"key":"sync:models:v1","value":"x","version":3}"#.into()),
            (409, r#"{"success":false,"errors":[{"key":"sync:models:v1","error":"version-mismatch","version":5,"value":null}]}"#.into()),
            (409, r#"{"success":false,"errors":[]}"#.into()),
            (200, r#"{"key":"sync:models:v1","value":"x","version":7}"#.into()),
            (200, r#"{"success":true,"results":[{"key":"sync:models:v1","version":8}]}"#.into()),
        ])
        .await;
        let v = push(&Http::new(&url, Some("t")), &KEY, &sample())
            .await
            .unwrap();
        assert_eq!(v, 8);
        let log = log.lock().unwrap();
        let versions: Vec<i64> = log
            .iter()
            .filter(|(m, ..)| m == "POST")
            .map(|(.., b)| b["mutations"][0]["version"].as_i64().unwrap())
            .collect();
        assert_eq!(versions, [3, 5, 7]);
    }

    #[tokio::test]
    async fn push_gives_up_after_five_conflicts() {
        let conflict = r#"{"success":false,"errors":[{"version":1}]}"#.to_string();
        let mut r = vec![(404, "{}".to_string())];
        r.extend((0..5).map(|_| (409, conflict.clone())));
        let (url, log) = mock_server(r).await;
        let err = push(&Http::new(&url, Some("t")), &KEY, &sample())
            .await
            .unwrap_err();
        assert!(matches!(err, HappyError::Http(_)), "{err:?}");
        assert_eq!(
            log.lock()
                .unwrap()
                .iter()
                .filter(|(m, ..)| m == "POST")
                .count(),
            5
        );
    }

    #[tokio::test]
    async fn push_401_is_token_rejected() {
        let (url, _) = mock_server(vec![(401, r#"{"error":"unauthorized"}"#.into())]).await;
        let err = push(&Http::new(&url, Some("t")), &KEY, &sample())
            .await
            .unwrap_err();
        assert!(matches!(err, HappyError::TokenRejected), "{err:?}");
    }
}
