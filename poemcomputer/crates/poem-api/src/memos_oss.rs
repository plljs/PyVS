//! OSS SDK v2 compatible V4 header signing and guarded skill-object transport.
use hmac::{Hmac, Mac};
use poem_sandbox::NetworkGuard;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Duration};
pub struct Credentials {
    pub access_key_id: String,
    pub access_key_secret: String,
    pub security_token: Option<String>,
}
pub struct OssClient {
    endpoint: reqwest::Url,
    bucket: String,
    region: String,
    credentials: Credentials,
    guard: NetworkGuard,
    timeout: Duration,
    path_style: bool,
}
fn uri(text: &str) -> String {
    text.as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~/".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn hmac(key: &[u8], text: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC supports every key length");
    mac.update(text.as_bytes());
    mac.finalize().into_bytes().to_vec()
}
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 4096
        || key.starts_with('/')
        || key.ends_with('/')
        || key
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || key.chars().any(|c| c.is_control() || c == '\\')
    {
        return Err("invalid OSS object key".into());
    }
    Ok(())
}
/// No additional headers are selected for skill PUT/DELETE. All x-oss-* and
/// content-type headers are signed, exactly as SignerV4._auth_header does.
pub fn signed_headers(
    method: &str,
    bucket: &str,
    key: &str,
    region: &str,
    credentials: &Credentials,
    time: chrono::DateTime<chrono::Utc>,
    content_type: Option<&str>,
) -> Result<BTreeMap<String, String>, String> {
    validate_key(key)?;
    if !matches!(method, "PUT" | "DELETE") {
        return Err("unsupported OSS skill operation".into());
    }
    if credentials.access_key_id.is_empty() || credentials.access_key_secret.is_empty() {
        return Err("OSS credentials are required".into());
    }
    let timestamp = time.format("%Y%m%dT%H%M%SZ").to_string();
    let date = time.format("%Y%m%d").to_string();
    let scope = format!("{date}/{region}/oss/aliyun_v4_request");
    let mut headers = BTreeMap::from([
        ("x-oss-date".into(), timestamp.clone()),
        ("x-oss-content-sha256".into(), "UNSIGNED-PAYLOAD".into()),
    ]);
    if let Some(content_type) = content_type {
        headers.insert("content-type".into(), content_type.into());
    }
    if let Some(token) = &credentials.security_token {
        if !token.is_empty() {
            headers.insert("x-oss-security-token".into(), token.clone());
        }
    }
    for value in headers.values() {
        reqwest::header::HeaderValue::from_str(value).map_err(|_| "invalid OSS signing header")?;
    }
    let canonical_headers = headers
        .iter()
        .map(|(key, value)| format!("{key}:{value}\n"))
        .collect::<String>();
    let canonical = format!(
        "{method}\n{}\n\n{canonical_headers}\n\nUNSIGNED-PAYLOAD",
        uri(&format!("/{bucket}/{key}"))
    );
    let to_sign = format!(
        "OSS4-HMAC-SHA256\n{timestamp}\n{scope}\n{:x}",
        Sha256::digest(canonical.as_bytes())
    );
    let date_key = hmac(
        format!("aliyun_v4{}", credentials.access_key_secret).as_bytes(),
        &date,
    );
    let region_key = hmac(&date_key, region);
    let service_key = hmac(&region_key, "oss");
    let signing_key = hmac(&service_key, "aliyun_v4_request");
    let signature = hex::encode(hmac(&signing_key, &to_sign));
    headers.insert(
        "date".into(),
        time.format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
    );
    headers.insert(
        "authorization".into(),
        format!(
            "OSS4-HMAC-SHA256 Credential={}/{scope},Signature={signature}",
            credentials.access_key_id
        ),
    );
    Ok(headers)
}
impl OssClient {
    pub fn new(
        endpoint: &str,
        bucket: &str,
        region: &str,
        credentials: Credentials,
        guard: NetworkGuard,
        timeout: Duration,
        path_style: bool,
    ) -> Result<Self, String> {
        if !(3..=63).contains(&bucket.len())
            || !bucket
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || bucket.starts_with('-')
            || bucket.ends_with('-')
        {
            return Err("invalid OSS bucket name".into());
        }
        if region.is_empty()
            || region.len() > 63
            || !region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("invalid OSS signing region".into());
        }
        if credentials.access_key_id.is_empty()
            || credentials.access_key_secret.is_empty()
            || credentials
                .access_key_id
                .chars()
                .any(|c| c.is_control() || c == '/' || c == ',')
        {
            return Err("invalid OSS credentials".into());
        }
        let endpoint = if endpoint.contains("://") {
            endpoint.into()
        } else {
            format!("https://{endpoint}")
        };
        let endpoint = reqwest::Url::parse(&endpoint).map_err(|_| "invalid OSS endpoint")?;
        if !matches!(endpoint.scheme(), "https" | "http")
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.path() != "/"
        {
            return Err("invalid OSS service endpoint".into());
        }
        let client = Self {
            endpoint,
            bucket: bucket.into(),
            region: region.into(),
            credentials,
            guard,
            timeout,
            path_style,
        };
        client
            .guard
            .check_url(client.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(client)
    }
    pub fn object_url(&self, key: &str) -> Result<reqwest::Url, String> {
        validate_key(key)?;
        let mut endpoint = self.endpoint.clone();
        if !self.path_style {
            let host = format!("{}.{}", self.bucket, self.endpoint.host_str().unwrap());
            endpoint
                .set_host(Some(&host))
                .map_err(|_| "invalid OSS bucket host")?;
        }
        let path = if self.path_style {
            format!("/{}/{key}", self.bucket)
        } else {
            format!("/{key}")
        };
        endpoint.set_path(&uri(&path));
        self.guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(endpoint)
    }
    fn execute(&self, method: &str, key: &str, body: Option<Vec<u8>>) -> Result<String, String> {
        let url = self.object_url(key)?;
        let headers = signed_headers(
            method,
            &self.bucket,
            key,
            &self.region,
            &self.credentials,
            chrono::Utc::now(),
            if method == "PUT" {
                Some("application/zip")
            } else {
                None
            },
        )?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(url.as_str()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid OSS proxy")?);
        }
        let client = builder
            .build()
            .map_err(|_| "OSS transport initialization failed")?;
        let mut request = client.request(
            reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
            url.clone(),
        );
        for (key, value) in headers {
            request = request.header(&key, &value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request.send().map_err(|_| "OSS request transport failed")?;
        let expected = if method == "PUT" { 200 } else { 204 };
        if response.status().as_u16() != expected {
            return Err(format!(
                "OSS {method} failed with HTTP {}",
                response.status().as_u16()
            ));
        }
        Ok(url.into())
    }
    pub fn put_zip(&self, key: &str, bytes: &[u8]) -> Result<String, String> {
        if bytes.len() > 10 * 1024 * 1024 {
            return Err("OSS skill ZIP exceeds 10 MiB".into());
        }
        self.execute("PUT", key, Some(bytes.to_vec()))
    }
    pub fn delete_object(&self, key: &str) -> Result<(), String> {
        self.execute("DELETE", key, None).map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn credentials(token: Option<String>) -> Credentials {
        Credentials {
            access_key_id: "test-id".into(),
            access_key_secret: "test-secret".into(),
            security_token: token,
        }
    }
    #[test]
    fn unchanged_official_sdk_v4_reference() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/oss_v4_reference.json")).unwrap();
        let time = chrono::DateTime::parse_from_rfc3339("2026-10-16T10:20:30Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        for case in fixture["cases"].as_array().unwrap() {
            let method = case["method"].as_str().unwrap();
            let actual = signed_headers(
                method,
                "test-bucket",
                case["key"].as_str().unwrap(),
                "cn-hangzhou",
                &credentials(case["token"].as_str().map(str::to_owned)),
                time,
                if method == "PUT" {
                    Some("application/zip")
                } else {
                    None
                },
            )
            .unwrap();
            assert_eq!(serde_json::json!(actual), case["headers"]);
        }
    }
    fn server(statuses: Vec<u16>) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for status in statuses {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0; 4096];
                let header_end = loop {
                    if let Some(index) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                        break index + 4;
                    }
                    let read = socket.read(&mut chunk).unwrap();
                    assert_ne!(read, 0);
                    bytes.extend_from_slice(&chunk[..read]);
                };
                let header = String::from_utf8(bytes[..header_end].to_vec()).unwrap();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while bytes.len() < header_end + length {
                    let read = socket.read(&mut chunk).unwrap();
                    assert_ne!(read, 0);
                    bytes.extend_from_slice(&chunk[..read]);
                }
                requests.push((header, bytes[header_end..header_end + length].to_vec()));
                write!(
                    socket,
                    "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
            requests
        });
        (endpoint, thread)
    }
    #[test]
    fn actual_put_delete_transport_signs_and_rejects_non_success_without_secret_errors() {
        let (endpoint, server) = server(vec![200, 204, 403]);
        let client = OssClient::new(
            &endpoint,
            "test-bucket",
            "cn-hangzhou",
            credentials(Some("test-sts".into())),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
            true,
        )
        .unwrap();
        let url = client
            .put_zip("skills/中文 space/name.zip", b"actual ZIP bytes")
            .unwrap();
        assert!(url.contains("%E4%B8%AD%E6%96%87%20space"));
        assert!(!url.contains("%25E4"));
        client.delete_object("skills/中文 space/name.zip").unwrap();
        let error = client.put_zip("skills/fail.zip", b"failed").unwrap_err();
        assert_eq!(error, "OSS PUT failed with HTTP 403");
        let requests = server.join().unwrap();
        assert_eq!(requests[0].1, b"actual ZIP bytes");
        assert!(
            requests[0]
                .0
                .starts_with("PUT /test-bucket/skills/%E4%B8%AD%E6%96%87%20space/name.zip")
        );
        assert!(requests[1].0.starts_with("DELETE /test-bucket/skills/"));
        assert!(requests[1].1.is_empty());
        for (header, _) in requests {
            let header = header.to_lowercase();
            assert!(header.contains("authorization: oss4-hmac-sha256 credential=test-id/"));
            assert!(header.contains("x-oss-security-token: test-sts"));
            assert!(!header.contains("test-secret"));
        }
    }
    #[test]
    fn rejects_bad_endpoints_traversal_and_denied_guard() {
        assert!(
            OssClient::new(
                "http://127.0.0.1:1",
                "test-bucket",
                "cn-hangzhou",
                credentials(None),
                NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll),
                Duration::from_secs(1),
                true
            )
            .is_err()
        );
        for key in ["../escape", "a/../escape", "/absolute", "a\\escape"] {
            assert!(
                signed_headers(
                    "PUT",
                    "test-bucket",
                    key,
                    "cn-hangzhou",
                    &credentials(None),
                    chrono::Utc::now(),
                    None
                )
                .is_err()
            );
        }
        for endpoint in [
            "file:///tmp",
            "https://user:pass@example.test",
            "https://example.test/path",
            "https://example.test/?query=x",
        ] {
            assert!(
                OssClient::new(
                    endpoint,
                    "test-bucket",
                    "cn-hangzhou",
                    credentials(None),
                    NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll),
                    Duration::from_secs(1),
                    false
                )
                .is_err()
            );
        }
    }
}
