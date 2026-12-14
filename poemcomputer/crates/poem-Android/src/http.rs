//! Happy 服务器 HTTP 接口：建会话、发消息、补取消息。

use crate::HappyError;
use serde_json::{Value, json};
use std::time::Duration;

pub const CLIENT_TAG: &str = concat!("poem/", env!("CARGO_PKG_VERSION"));
/// 单个会话最多上传的管理员副本数。
pub const MAX_ADMIN_KEYS: usize = 8;

/// 补取到的一条消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedMessage {
    pub seq: u64,
    /// `content.t == "encrypted"` 时的密文（base64）；否则 `None`。
    pub cipher: Option<String>,
}

#[derive(Clone)]
pub struct Http {
    base: String,
    token: Option<String>,
    client: reqwest::Client,
    /// 服务器在令牌快到期时,会在响应头 `X-Relay-Renewed-Token` 给新令牌。收到后调用它保存(旧令牌, 新令牌)。
    on_renewed: Option<std::sync::Arc<dyn Fn(&str, &str) + Send + Sync>>,
}

impl Http {
    pub fn new(base: &str, token: Option<&str>) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            token: token.map(str::to_string),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                // An authenticated relay request must never follow a redirect
                // to a different origin or downgrade to plaintext HTTP.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client"),
            on_renewed: None,
        }
    }

    /// 令牌续期后的保存回调(见 [`Http::on_renewed`])。
    pub fn with_renewal(mut self, f: std::sync::Arc<dyn Fn(&str, &str) + Send + Sync>) -> Self {
        self.on_renewed = Some(f);
        self
    }

    /// 响应成功且带了合规的新令牌时,交给回调保存。长度/格式不对一律忽略。
    fn note_renewed(&self, resp: &reqwest::Response) {
        let (Some(old), Some(cb)) = (self.token.as_deref(), self.on_renewed.as_ref()) else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Some(new) = resp
            .headers()
            .get("x-relay-renewed-token")
            .and_then(|v| v.to_str().ok())
        else {
            return;
        };
        if (20..=2048).contains(&new.len()) && new.matches('.').count() == 2 && new != old {
            cb(old, new);
        }
    }

    fn req(&self, m: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, HappyError> {
        validate_server_base(&self.base)?;
        if !path.starts_with('/') {
            return Err(HappyError::Http("relay API path must be absolute".into()));
        }
        let mut r = self
            .client
            .request(m, format!("{}{}", self.base, path))
            .header("X-Happy-Client", CLIENT_TAG);
        if let Some(t) = &self.token {
            r = r.bearer_auth(t);
        }
        Ok(r)
    }

    /// 发请求并返回响应 JSON(响应体为空时返回 `Null`)。非 2xx 时返回 `HappyError::Api`,
    /// 带上响应体里的 `error` 文本、`code` 和完整 body。
    pub async fn request_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, HappyError> {
        let mut r = self.req(method, path)?;
        if let Some(b) = body {
            r = r.json(b);
        }
        let resp = r.send().await?;
        self.note_renewed(&resp);
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(api_error(status.as_u16(), &text));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, HappyError> {
        self.request_json(reqwest::Method::POST, path, Some(body))
            .await
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, HappyError> {
        self.request_json(reqwest::Method::GET, path, None).await
    }

    pub async fn put_json(&self, path: &str, body: &Value) -> Result<Value, HappyError> {
        self.request_json(reqwest::Method::PUT, path, Some(body))
            .await
    }

    pub async fn delete_json(&self, path: &str) -> Result<Value, HappyError> {
        self.request_json(reqwest::Method::DELETE, path, None).await
    }

    /// 取管理员聊天公钥 `(kid, 公钥)`。404、无 `keys` 或条目非法都视为未启用,返回空 Vec;
    /// 仅网络/其它服务器错误返回 `Err`(调用方应降级为不带管理员副本)。
    pub async fn get_admin_chat_keys(&self) -> Result<Vec<(String, [u8; 32])>, HappyError> {
        let resp = self
            .req(reqwest::Method::GET, "/v1/account/admin-chat-key")?
            .send()
            .await?;
        if resp.status().as_u16() == 404 {
            return Ok(Vec::new());
        }
        let v: Value = ok_or_api(resp).await?.json().await.unwrap_or(Value::Null);
        Ok(parse_admin_keys(&v))
    }

    /// 建会话，返回响应中的 `session` 对象。`admin_boxes` 为 `(kid, box_b64)`,可空。
    pub async fn create_session(
        &self,
        tag: &str,
        metadata_b64: &str,
        agent_state_b64: Option<&str>,
        data_key_b64: &str,
        admin_boxes: Option<&[(String, String)]>,
    ) -> Result<Value, HappyError> {
        let mut body = json!({
            "tag": tag,
            "metadata": metadata_b64,
            "agentState": agent_state_b64,
            "dataEncryptionKey": data_key_b64,
        });
        if let Some(boxes) = admin_boxes.filter(|b| !b.is_empty()) {
            body["adminKeyBoxes"] = boxes
                .iter()
                .take(MAX_ADMIN_KEYS)
                .map(|(kid, b)| json!({"kid": kid, "box": b}))
                .collect();
        }
        let resp = self
            .req(reqwest::Method::POST, "/v1/sessions")?
            .json(&body)
            .send()
            .await?;
        let mut v: Value = ok_or_api(resp).await?.json().await?;
        match v.get_mut("session") {
            Some(s) => Ok(s.take()),
            None => Err(HappyError::Http("响应缺少 session".into())),
        }
    }

    /// 发消息（单批最多 50，调用方保证）。`messages` 为 `(content_b64, local_id, admin_text)`；
    /// `admin_text` 是给服务器管理员查看的文本副本（可空），服务器用自己的密钥加密落库。
    pub async fn post_messages(
        &self,
        sid: &str,
        messages: &[(String, String, Option<String>)],
    ) -> Result<(), HappyError> {
        let batch: Vec<Value> = messages
            .iter()
            .map(|(c, l, a)| match a {
                Some(t) => json!({"content": c, "localId": l, "adminText": t}),
                None => json!({"content": c, "localId": l}),
            })
            .collect();
        let resp = self
            .req(
                reqwest::Method::POST,
                &format!("/v3/sessions/{sid}/messages"),
            )?
            .json(&json!({"messages": batch}))
            .send()
            .await?;
        ok_or_api(resp).await?;
        Ok(())
    }

    /// 补取 `after_seq` 之后的消息，返回 `(messages, has_more)`。
    pub async fn get_messages(
        &self,
        sid: &str,
        after_seq: u64,
        limit: u32,
    ) -> Result<(Vec<FetchedMessage>, bool), HappyError> {
        let resp = self
            .req(
                reqwest::Method::GET,
                &format!("/v3/sessions/{sid}/messages"),
            )?
            .query(&[
                ("after_seq", after_seq.to_string()),
                ("limit", limit.to_string()),
            ])
            .send()
            .await?;
        let v: Value = ok_or_api(resp).await?.json().await?;
        Ok(parse_fetched(&v))
    }
}

fn validate_server_base(base: &str) -> Result<(), HappyError> {
    let url = url::Url::parse(base)
        .map_err(|_| HappyError::Http("relay server URL is invalid".into()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(HappyError::Http(
            "relay server URL must use HTTP or HTTPS and include a host".into(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HappyError::Http(
            "relay server URL must not contain user information".into(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(HappyError::Http(
            "relay server URL must not contain a query or fragment".into(),
        ));
    }
    if url.scheme() == "http" {
        let loopback = match url.host() {
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            Some(url::Host::Domain(host)) => {
                host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
            }
            None => false,
        };
        if !loopback {
            return Err(HappyError::Http(
                "remote relay servers must use HTTPS; plaintext HTTP is limited to loopback".into(),
            ));
        }
    }
    Ok(())
}

/// 非 2xx 响应转成 `HappyError::Api`(保留状态码,上层才能识别 401 令牌失效)。
async fn ok_or_api(resp: reqwest::Response) -> Result<reqwest::Response, HappyError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let text = resp.text().await?;
    Err(api_error(status.as_u16(), &text))
}

/// 由非 2xx 响应构造 `HappyError::Api`。
pub fn api_error(status: u16, body: &str) -> HappyError {
    let data = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let code = data["code"].as_str().map(str::to_string);
    HappyError::Api {
        status,
        message: error_message(body),
        code,
        data,
    }
}

/// 从错误响应体里取 `error` 字段;不是 JSON 就原样截断返回。
pub fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(200).collect())
}

/// 解析 `admin-chat-key` 响应;非法条目跳过,最多取 8 把;`kid` 与公钥不一致的条目也丢弃。
pub fn parse_admin_keys(v: &Value) -> Vec<(String, [u8; 32])> {
    v["keys"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|k| {
                    let kid = k["kid"].as_str()?;
                    let raw = crate::crypto::unb64(k["publicKey"].as_str()?).ok()?;
                    let pk: [u8; 32] = raw.try_into().ok()?;
                    (crate::crypto::kid_of(&pk) == kid).then(|| (kid.to_string(), pk))
                })
                .take(MAX_ADMIN_KEYS)
                .collect()
        })
        .unwrap_or_default()
}

/// 解析补取响应；缺字段的条目被跳过，不 panic。
pub fn parse_fetched(v: &Value) -> (Vec<FetchedMessage>, bool) {
    let msgs = v["messages"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    let seq = m["seq"].as_u64()?;
                    let cipher = (m["content"]["t"] == "encrypted")
                        .then(|| m["content"]["c"].as_str().map(str::to_string))
                        .flatten();
                    Some(FetchedMessage { seq, cipher })
                })
                .collect()
        })
        .unwrap_or_default();
    (msgs, v["hasMore"].as_bool().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_http_transport_rejects_remote_plaintext_and_url_secrets() {
        for base in [
            "http://relay.example.com",
            "http://192.0.2.10:27197",
            "https://user:password@example.com",
            "https://relay.example.com/?token=secret",
            "https://relay.example.com/#token",
        ] {
            assert!(
                Http::new(base, Some("sensitive-token"))
                    .req(reqwest::Method::GET, "/v1/ping")
                    .is_err(),
                "accepted unsafe relay URL {base}"
            );
        }
    }

    #[test]
    fn loopback_http_and_https_relay_urls_are_accepted() {
        for base in [
            "http://localhost:27197",
            "http://127.0.0.1:27197",
            "http://[::1]:27197",
            "https://relay.example.com",
        ] {
            assert!(
                Http::new(base, Some("token"))
                    .req(reqwest::Method::GET, "/v1/ping")
                    .is_ok(),
                "rejected allowed relay URL {base}"
            );
        }
    }

    #[test]
    fn api_paths_must_be_absolute_paths() {
        assert!(
            Http::new("https://relay.example.com", None)
                .req(reqwest::Method::GET, "https://attacker.example/path")
                .is_err()
        );
    }

    #[tokio::test]
    async fn authenticated_requests_do_not_follow_cross_origin_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = relay.local_addr().unwrap();
        let redirect_target = TcpListener::bind("127.0.0.1:0").await.unwrap();

        let relay_task = tokio::spawn(async move {
            let (mut stream, _) = relay.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{}:{}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                redirect_target.local_addr().unwrap().ip(),
                redirect_target.local_addr().unwrap().port(),
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
            redirect_target
        });

        let client = Http::new(&format!("http://{relay_addr}"), Some("sensitive-token"));
        let error = client.get_json("/v1/ping").await.unwrap_err();
        assert!(matches!(error, HappyError::Api { status: 302, .. }));

        let redirect_target = relay_task.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), redirect_target.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn parses_fetch_response() {
        let v = json!({"messages":[
            {"seq":1,"content":{"t":"encrypted","c":"AAA"}},
            {"seq":2,"content":{"t":"plain"}},
            {"nope":1}
        ],"hasMore":true});
        let (m, more) = parse_fetched(&v);
        assert!(more);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].cipher.as_deref(), Some("AAA"));
        assert_eq!(m[1].cipher, None);
        assert_eq!(parse_fetched(&json!({})), (vec![], false));
    }

    #[test]
    fn parses_admin_keys_and_skips_bad_entries() {
        let pk = [5u8; 32];
        let kid = crate::crypto::kid_of(&pk);
        let v = json!({"keys":[
            {"kid": kid, "publicKey": crate::crypto::b64(&pk)},
            {"kid": "0000000000000000", "publicKey": crate::crypto::b64(&pk)},
            {"kid": kid, "publicKey": "AAAA"},
            {"nope": 1}
        ]});
        assert_eq!(parse_admin_keys(&v), vec![(kid, pk)]);
        assert!(parse_admin_keys(&json!({})).is_empty());
        assert!(parse_admin_keys(&json!({"keys": null})).is_empty());
    }

    #[test]
    fn api_error_keeps_code_and_data() {
        match api_error(
            401,
            r#"{"error":"2fa needed","code":"2fa_required","challenge":"abc"}"#,
        ) {
            HappyError::Api {
                status,
                message,
                code,
                data,
            } => {
                assert_eq!(status, 401);
                assert_eq!(message, "2fa needed");
                assert_eq!(code.as_deref(), Some("2fa_required"));
                assert_eq!(data["challenge"], "abc");
            }
            other => panic!("unexpected {other:?}"),
        }
        match api_error(502, "<html>bad gateway</html>") {
            HappyError::Api {
                code,
                data,
                message,
                ..
            } => {
                assert!(code.is_none());
                assert!(data.is_null());
                assert!(message.contains("bad gateway"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
