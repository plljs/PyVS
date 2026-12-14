//! OpenAI-compatible portion of MemOS UniversalAPIEmbedder (Apache-2.0).
use poem_sandbox::NetworkGuard;
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;

pub struct EmbeddingClient {
    endpoint: Url,
    key: String,
    model: String,
    dimensions: Option<usize>,
    guard: NetworkGuard,
    headers: reqwest::header::HeaderMap,
    azure: bool,
    max_tokens: Option<i64>,
    timeout: Option<Duration>,
    ollama: bool,
    model_checked: std::sync::Once,
    ark: Option<(usize, bool)>,
}
/// Actual generating identity accompanies vectors, including backup responses.
#[derive(Debug, PartialEq)]
pub struct EmbeddingBatch {
    pub vectors: Vec<Vec<f64>>,
    pub model: String,
    pub endpoint: String,
    pub used_backup: bool,
}
pub struct UniversalEmbeddingClient {
    primary: EmbeddingClient,
    backup: Option<EmbeddingClient>,
}
impl UniversalEmbeddingClient {
    pub fn new(primary: EmbeddingClient, backup: Option<EmbeddingClient>) -> Result<Self, String> {
        if backup
            .as_ref()
            .is_some_and(|client| client.dimensions != primary.dimensions)
        {
            return Err("backup embedding dimensions must match primary configuration".into());
        }
        Ok(Self { primary, backup })
    }
    pub fn embed(&self, texts: &[String]) -> Result<EmbeddingBatch, String> {
        // Policy denial is an authorization failure, not a provider outage.
        self.primary
            .guard
            .check_url(self.primary.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        match self.primary.embed(texts) {
            Ok(vectors) => Ok(self.batch(&self.primary, vectors, false)),
            Err(primary_error) => {
                let Some(backup) = &self.backup else {
                    return Err(primary_error);
                };
                backup
                    .guard
                    .check_url(backup.endpoint.as_str())
                    .map_err(|e| e.to_string())?;
                let vectors = backup.embed(texts).map_err(|backup_error| {
                    format!("primary and backup embedding requests failed: {backup_error}")
                })?;
                Ok(self.batch(backup, vectors, true))
            }
        }
    }
    fn batch(
        &self,
        client: &EmbeddingClient,
        vectors: Vec<Vec<f64>>,
        used_backup: bool,
    ) -> EmbeddingBatch {
        EmbeddingBatch {
            vectors,
            model: client.model.clone(),
            endpoint: client.endpoint.to_string(),
            used_backup,
        }
    }
}
impl EmbeddingClient {
    pub fn new(
        base: &str,
        key: String,
        model: String,
        dimensions: Option<usize>,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let mut endpoint =
            Url::parse(base).map_err(|_| "invalid embedding endpoint".to_string())?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("invalid embedding endpoint".into());
        }
        if model.trim().is_empty() || dimensions == Some(0) {
            return Err("invalid embedding model or dimensions".into());
        }
        let path = endpoint.path().trim_end_matches('/');
        if !path.ends_with("/embeddings") {
            endpoint.set_path(&format!("{path}/embeddings"));
        }
        guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            endpoint,
            key,
            model,
            dimensions,
            guard,
            headers: Default::default(),
            azure: false,
            max_tokens: None,
            timeout: None,
            ollama: false,
            model_checked: std::sync::Once::new(),
            ark: None,
        })
    }
    pub fn ark(
        base: &str,
        key: String,
        model: String,
        chunk_size: usize,
        multimodal: bool,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        if chunk_size == 0 {
            return Err("Ark embedding chunk size must be positive".into());
        }
        let model = if model.is_empty() {
            "doubao-embedding-vision-250615".into()
        } else {
            model
        };
        let mut client = Self::new(base, key, model, None, guard)?;
        if multimodal {
            let path = format!("{}/multimodal", client.endpoint.path());
            client.endpoint.set_path(&path);
        }
        client.ark = Some((chunk_size, multimodal));
        // The Python Ark SDK uses its own default timeout; the
        // MOS_EMBEDDER_TIMEOUT override belongs to UniversalAPIEmbedder.
        client.timeout = Some(Duration::from_secs(30));
        client
            .guard
            .check_url(client.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(client)
    }
    pub fn ollama(
        base: &str,
        _key: String,
        model: String,
        _dimensions: Option<usize>,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let model = if model.is_empty() {
            "nomic-embed-text:latest".into()
        } else {
            model
        };
        let mut client = Self::new(base, String::new(), model, None, guard)?;
        client.endpoint.set_path("/api/embed");
        client.ollama = true;
        // The Ollama Python client controls its own timeout independently.
        client.timeout = Some(Duration::from_secs(30));
        client
            .guard
            .check_url(client.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(client)
    }
    pub fn with_max_tokens(mut self, max_tokens: Option<i64>) -> Self {
        self.max_tokens = max_tokens;
        self
    }
    pub fn azure(
        base: &str,
        key: String,
        model: String,
        dimensions: Option<usize>,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let mut client = Self::new(base, key, model, dimensions, guard)?;
        client.endpoint.set_path(
            base.trim_end_matches('/')
                .parse::<Url>()
                .map_err(|_| "invalid Azure embedding endpoint")?
                .path()
                .trim_end_matches('/'),
        );
        {
            let model = client.model.clone();
            let mut segments = client
                .endpoint
                .path_segments_mut()
                .map_err(|_| "invalid Azure embedding endpoint")?;
            segments
                .pop_if_empty()
                .push("openai")
                .push("deployments")
                .push(&model)
                .push("embeddings");
        }
        client
            .endpoint
            .set_query(Some("api-version=2024-03-01-preview"));
        client
            .guard
            .check_url(client.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        client.azure = true;
        Ok(client)
    }
    fn request(
        &self,
        client: &reqwest::blocking::Client,
        body: &Value,
    ) -> reqwest::blocking::RequestBuilder {
        let request = client.post(self.endpoint.clone());
        let request = if self.ollama {
            request
        } else if self.azure {
            request.header("api-key", &self.key)
        } else {
            request.bearer_auth(&self.key)
        };
        request.headers(self.headers.clone()).json(body)
    }
    pub fn with_headers(
        mut self,
        headers: &serde_json::Map<String, Value>,
    ) -> Result<Self, String> {
        for (name, value) in headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| "invalid embedding header name")?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err("embedding routing/framing headers cannot be overridden".into());
            }
            let value = value
                .as_str()
                .ok_or("embedding header value must be a string")?;
            let value = reqwest::header::HeaderValue::from_str(value)
                .map_err(|_| "invalid embedding header value")?;
            self.headers.insert(name, value);
        }
        Ok(self)
    }
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
        if let Some((chunk_size, _)) = self.ark {
            let mut vectors = Vec::new();
            let mut dimension = None;
            for chunk in texts.chunks(chunk_size) {
                for vector in self.embed_request(chunk)? {
                    if dimension.is_some_and(|dimension| dimension != vector.len()) {
                        return Err("Ark batch embedding dimension mismatch".into());
                    }
                    dimension = Some(vector.len());
                    vectors.push(vector);
                }
            }
            return Ok(vectors);
        }
        self.embed_request(texts)
    }
    fn embed_request(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        // UniversalAPIEmbedder reads MOS_EMBEDDER_TIMEOUT on every embed
        // call. Provider-specific Ollama/Ark clients keep their own timeout.
        let timeout = match self.timeout {
            Some(timeout) => timeout,
            None => {
                let value = std::env::var("MOS_EMBEDDER_TIMEOUT").unwrap_or_else(|_| "5".into());
                let seconds = value
                    .parse::<u64>()
                    .map_err(|_| "invalid MOS_EMBEDDER_TIMEOUT".to_string())?;
                Duration::from_secs(seconds)
            }
        };
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(self.endpoint.as_str()) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy).map_err(|_| "invalid embedding proxy".to_string())?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| "embedding HTTP initialization failed".to_string())?;
        if self.ollama {
            self.model_checked.call_once(|| {
                if self.ensure_ollama_model(&client).is_err() {
                    tracing::warn!(
                        "Ollama model verification failed; attempting embedding as upstream does"
                    );
                }
            });
        }
        let texts: Vec<_> = texts
            .iter()
            // Python sanitizes every provider input before truncation. Rust
            // strings cannot contain UTF-16 surrogates, but may contain the
            // replacement marker produced by failed decoding; remove it for
            // Ollama/Ark as well so provider behavior stays equivalent.
            .map(|text| truncate_embedding_text(&text.replace('\u{fffd}', ""), self.max_tokens))
            .collect();
        let mut body = json!({"model":self.model,"input":texts,"encoding_format":"float"});
        if self.ollama {
            body.as_object_mut().unwrap().remove("encoding_format");
        }
        if self.ark.is_some_and(|(_, multimodal)| multimodal) {
            body["input"] = json!(
                texts
                    .iter()
                    .map(|text| json!({"type":"text","text":text}))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(dimensions) = self.dimensions {
            body["dimensions"] = json!(dimensions);
        }
        let mut response = self
            .request(&client, &body)
            .send()
            .map_err(|_| "embedding request failed".to_string())?;
        if response.status() == reqwest::StatusCode::BAD_REQUEST && self.dimensions.is_some() {
            let details: Value = response
                .json()
                .map_err(|_| "embedding returned HTTP 400".to_string())?;
            if !Self::dimensions_unsupported(&details) {
                return Err("embedding returned HTTP 400".into());
            }
            body.as_object_mut().unwrap().remove("dimensions");
            self.guard
                .check_url(self.endpoint.as_str())
                .map_err(|error| error.to_string())?;
            response = self
                .request(&client, &body)
                .send()
                .map_err(|_| "embedding retry failed".to_string())?;
        }
        if !response.status().is_success() {
            return Err(format!(
                "embedding returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let response: Value = response
            .json()
            .map_err(|_| "invalid embedding response JSON".to_string())?;
        if let Some((_, multimodal)) = self.ark {
            let data = &response["data"];
            let rows = if data.is_object() {
                vec![data.clone()]
            } else {
                data.as_array().ok_or("invalid Ark embedding data")?.clone()
            };
            let count = if multimodal { rows.len() } else { texts.len() };
            let rows = rows
                .iter()
                .enumerate()
                .map(|(index, row)| json!({"index":index,"embedding":row["embedding"]}))
                .collect::<Vec<_>>();
            return Self::decode(&json!({"data":rows}), count, None);
        }
        if self.ollama {
            let rows = response["embeddings"]
                .as_array()
                .ok_or("Ollama embedding response has no embeddings")?;
            let rows = rows
                .iter()
                .enumerate()
                .map(|(index, vector)| json!({"index":index,"embedding":vector}))
                .collect::<Vec<_>>();
            return Self::decode(&json!({"data":rows}), texts.len(), None);
        }
        Self::decode(&response, texts.len(), self.dimensions)
    }
    fn ensure_ollama_model(&self, client: &reqwest::blocking::Client) -> Result<(), String> {
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/api/tags");
        self.guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .get(endpoint.clone())
            .headers(self.headers.clone())
            .send()
            .map_err(|_| "Ollama model list failed")?;
        if !response.status().is_success() {
            return Err("Ollama model list failed".into());
        }
        let response: Value = response.json().map_err(|_| "invalid Ollama model list")?;
        let models = response["models"]
            .as_array()
            .ok_or("invalid Ollama model list")?;
        if models.iter().any(|model| {
            model["model"].as_str() == Some(self.model.as_str())
                || model["name"].as_str() == Some(self.model.as_str())
        }) {
            return Ok(());
        }
        endpoint.set_path("/api/pull");
        self.guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .post(endpoint)
            .headers(self.headers.clone())
            .json(&json!({"model":self.model,"stream":false}))
            .send()
            .map_err(|_| "Ollama model pull failed")?;
        if !response.status().is_success() {
            return Err("Ollama model pull failed".into());
        }
        let response: Value = response
            .json()
            .map_err(|_| "invalid Ollama model pull response")?;
        if response.get("error").is_some() || response["status"] != "success" {
            return Err("Ollama model pull did not complete".into());
        }
        Ok(())
    }
    /// MemOS retries only an explicit provider rejection of the dimensions
    /// parameter. The returned vector must still match canonical dimensions.
    pub fn dimensions_unsupported(body: &Value) -> bool {
        let details = body.get("error").unwrap_or(body);
        let param = details["param"].as_str().unwrap_or("").to_lowercase();
        let code = details["code"].as_str().unwrap_or("").to_lowercase();
        if param == "dimensions"
            && ["unsupported", "unknown", "unrecognized"]
                .iter()
                .any(|marker| code.contains(marker))
        {
            return true;
        }
        let message = details["message"].as_str().unwrap_or("").to_lowercase();
        [
            "dimensions is not supported",
            "dimensions not supported",
            "does not support dimensions",
            "unsupported parameter: dimensions",
            "unknown parameter: dimensions",
            "does not support matryoshka",
            "changing output dimensions is unsupported",
            "changing output dimensions will lead",
        ]
        .iter()
        .any(|marker| message.contains(marker))
    }
    pub fn decode(
        response: &Value,
        count: usize,
        dimensions: Option<usize>,
    ) -> Result<Vec<Vec<f64>>, String> {
        let rows = response["data"]
            .as_array()
            .ok_or("embedding response has no data")?;
        if rows.len() != count {
            return Err("embedding response count mismatch".into());
        }
        let mut vectors = vec![None; count];
        let mut expected = dimensions;
        for row in rows {
            let index = row["index"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or("invalid embedding index")?;
            if index >= count || vectors[index].is_some() {
                return Err("duplicate or out-of-range embedding index".into());
            }
            let vector: Vec<f64> = serde_json::from_value(row["embedding"].clone())
                .map_err(|_| "invalid embedding vector".to_string())?;
            let dimension = *expected.get_or_insert(vector.len());
            if dimension == 0 || vector.len() != dimension || vector.iter().any(|v| !v.is_finite())
            {
                return Err("embedding dimension or values mismatch".into());
            }
            vectors[index] = Some(vector);
        }
        vectors
            .into_iter()
            .map(|v| v.ok_or_else(|| "missing embedding index".into()))
            .collect()
    }
}
/// BaseEmbedder._truncate_texts uses Python character slicing, despite its
/// max_tokens name; negative limits remove that many trailing characters.
pub fn truncate_embedding_text(text: &str, limit: Option<i64>) -> String {
    let Some(limit) = limit else {
        return text.into();
    };
    let length = text.chars().count();
    let keep = if limit >= 0 {
        usize::try_from(limit).unwrap_or(usize::MAX).min(length)
    } else {
        length.saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    };
    text.chars().take(keep).collect()
}
/// Exact upstream fallback when an external tokenizer is unavailable.
pub fn heuristic_embedding_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let length = text.chars().count();
    let chinese = text
        .chars()
        .filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch))
        .count();
    chinese + ((length - chinese) / 4).max(1)
}
/// Upstream's separate token-aware helper; callers supply their tokenizer.
pub fn truncate_to_embedding_tokens(
    text: &str,
    limit: Option<i64>,
    count: impl Fn(&str) -> usize,
) -> String {
    let Some(limit) = limit.filter(|limit| *limit > 0) else {
        return text.into();
    };
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    if text.is_empty() || count(text) <= limit {
        return text.into();
    }
    let mut boundaries = text
        .char_indices()
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    boundaries.push(text.len());
    let (mut low, mut high, mut best) = (0, boundaries.len() - 1, 0);
    while low < high {
        let mid = (low + high + 1) / 2;
        if count(&text[..boundaries[mid]]) <= limit {
            best = mid;
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    text[..boundaries[best.max(1)]].into()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    fn ark_server(responses: Vec<Value>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut received = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = socket.read(&mut buffer).unwrap();
                    if n == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..n]);
                    if let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        let header = String::from_utf8_lossy(&received[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|s| s.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if received.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let body = response.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                requests.push(String::from_utf8(received).unwrap());
            }
            requests
        });
        (endpoint, handle)
    }

    #[test]
    fn ark_chunked_text_and_multimodal_requests_match_native_protocol() {
        for multimodal in [false, true] {
            let (base, server) = ark_server(vec![
                json!({"data":{"embedding":[1.,0.]}}),
                json!({"data":[{"embedding":[0.,1.]}]}),
            ]);
            let client = EmbeddingClient::ark(
                &format!("{base}/api/v3"),
                "ark-key".into(),
                String::new(),
                1,
                multimodal,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
            )
            .unwrap()
            .with_max_tokens(Some(2));
            assert_eq!(
                client
                    .embed(&["用户喜欢茶".into(), "coffee".into()])
                    .unwrap(),
                vec![vec![1., 0.], vec![0., 1.]]
            );
            let requests = server.join().unwrap();
            assert_eq!(requests.len(), 2);
            for (request, text) in requests.iter().zip(["用户", "co"]) {
                assert!(request.starts_with(if multimodal {
                    "POST /api/v3/embeddings/multimodal "
                } else {
                    "POST /api/v3/embeddings "
                }));
                assert!(
                    request
                        .to_lowercase()
                        .contains("authorization: bearer ark-key")
                );
                let body: Value =
                    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body["model"], "doubao-embedding-vision-250615");
                assert!(body.get("dimensions").is_none());
                assert_eq!(
                    body["input"],
                    if multimodal {
                        json!([{"type":"text","text":text}])
                    } else {
                        json!([text])
                    }
                );
            }
        }
    }
    #[test]
    fn ollama_checks_model_and_pulls_only_when_missing() {
        use std::io::{Read, Write};
        for missing in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let mut responses = vec![if missing {
                    json!({"models":[]})
                } else {
                    json!({"models":[{"model":"local-model"}]})
                }];
                if missing {
                    responses.push(json!({"status":"success"}));
                }
                responses.extend([
                    json!({"embeddings":[[1.,0.]]}),
                    json!({"embeddings":[[1.,0.]]}),
                ]);
                let mut requests = Vec::new();
                for response in responses {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut buf = [0; 4096];
                    loop {
                        let n = socket.read(&mut buf).unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&buf[..n]);
                        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let header = String::from_utf8_lossy(&bytes[..end]);
                            let length = header
                                .lines()
                                .find_map(|line| {
                                    line.to_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|value| value.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if bytes.len() >= end + 4 + length {
                                break;
                            }
                        }
                    }
                    requests.push(String::from_utf8(bytes).unwrap());
                    let body = response.to_string();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                }
                requests
            });
            let client = EmbeddingClient::ollama(
                &endpoint,
                String::new(),
                "local-model".into(),
                None,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
            )
            .unwrap();
            for _ in 0..2 {
                assert_eq!(client.embed(&["tea".into()]).unwrap(), vec![vec![1., 0.]]);
            }
            let requests = server.join().unwrap();
            assert!(requests[0].starts_with("GET /api/tags "));
            if missing {
                assert!(requests[1].starts_with("POST /api/pull "));
                let body: Value =
                    serde_json::from_str(requests[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body, json!({"model":"local-model","stream":false}));
            }
            assert!(requests.last().unwrap().starts_with("POST /api/embed "));
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.starts_with("GET "))
                    .count(),
                1
            );
        }
    }
    #[test]
    fn ollama_http_uses_native_body_and_ignores_dimensions() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"embeddings":[[1.,0.],[0.,1.]]}));
        let client = EmbeddingClient::ollama(
            &endpoint,
            "unused".into(),
            String::new(),
            Some(100),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap()
        .with_max_tokens(Some(2));
        client.model_checked.call_once(|| {});
        assert_eq!(
            client
                .embed(&["用户喜欢茶".into(), "coffee".into()])
                .unwrap(),
            vec![vec![1., 0.], vec![0., 1.]]
        );
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/embed "));
        assert!(!request.to_lowercase().contains("authorization:"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "nomic-embed-text:latest");
        assert_eq!(body["input"], json!(["用户", "co"]));
        assert!(body.get("dimensions").is_none());
        assert!(body.get("encoding_format").is_none());
    }
    #[test]
    fn character_limits_and_token_helper_follow_upstream_unicode_rules() {
        for (limit, expected) in [
            (Some(2), "用户"),
            (Some(0), ""),
            (Some(-2), "用户茶"),
            (None, "用户茶😀a"),
            (Some(i64::MIN), ""),
        ] {
            assert_eq!(truncate_embedding_text("用户茶😀a", limit), expected);
        }
        assert_eq!(heuristic_embedding_tokens(""), 0);
        assert_eq!(heuristic_embedding_tokens("用户"), 3);
        assert_eq!(heuristic_embedding_tokens("abcdefgh"), 2);
        assert_eq!(
            truncate_to_embedding_tokens("用户茶😀a", Some(2), |text| text.chars().count()),
            "用户"
        );
        assert_eq!(truncate_to_embedding_tokens("用户", Some(1), |_| 99), "用");
        assert_eq!(
            truncate_to_embedding_tokens("用户", Some(0), |_| 99),
            "用户"
        );
    }
    #[test]
    fn azure_deployment_is_one_encoded_segment_and_endpoint_is_guarded() {
        let guard = || NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll);
        let client = EmbeddingClient::azure(
            "https://example.test/prefix/",
            "key".into(),
            "model/other".into(),
            Some(2),
            guard(),
        )
        .unwrap();
        assert_eq!(
            client.endpoint.as_str(),
            "https://example.test/prefix/openai/deployments/model%2Fother/embeddings?api-version=2024-03-01-preview"
        );
        assert!(client.azure);
        assert!(
            EmbeddingClient::azure(
                "https://example.test",
                "key".into(),
                "model".into(),
                None,
                NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
            )
            .is_err()
        );
        for base in [
            "https://user:secret@example.test",
            "https://example.test?x=1",
            "https://example.test#fragment",
        ] {
            assert!(
                EmbeddingClient::azure(base, "key".into(), "model".into(), None, guard()).is_err()
            );
        }
    }
    #[test]
    fn backup_uses_independent_credentials_headers_and_reports_actual_identity() {
        let (primary, primary_server) =
            crate::memos_qdrant::tests::server(json!({"error":"unavailable"}));
        let (backup, backup_server) =
            crate::memos_qdrant::tests::server(json!({"data":[{"index":0,"embedding":[0.,1.]}]}));
        let guard = || {
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
        };
        let primary = EmbeddingClient::new(
            &primary,
            "primary-key".into(),
            "primary-model".into(),
            Some(2),
            guard(),
        )
        .unwrap();
        let backup_client = EmbeddingClient::new(
            &backup,
            "backup-key".into(),
            "backup-model".into(),
            Some(2),
            guard(),
        )
        .unwrap()
        .with_headers(json!({"x-backup-tenant":"backup"}).as_object().unwrap())
        .unwrap();
        let client = UniversalEmbeddingClient::new(primary, Some(backup_client)).unwrap();
        let result = client.embed(&["tea".into()]).unwrap();
        assert!(result.used_backup);
        assert_eq!(result.model, "backup-model");
        assert_eq!(result.endpoint, format!("{backup}/embeddings"));
        assert_eq!(result.vectors, vec![vec![0., 1.]]);
        let primary = primary_server.join().unwrap();
        let backup = backup_server.join().unwrap();
        assert!(
            primary
                .to_lowercase()
                .contains("authorization: bearer primary-key")
        );
        assert!(
            backup
                .to_lowercase()
                .contains("authorization: bearer backup-key")
        );
        assert!(backup.to_lowercase().contains("x-backup-tenant: backup"));
        let body: Value = serde_json::from_str(backup.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "backup-model");
        assert_eq!(body["dimensions"], 2);
        assert_eq!(body["input"], json!(["tea"]));
    }
    #[test]
    fn successful_primary_preserves_identity_and_does_not_contact_backup() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"data":[{"index":0,"embedding":[1.,0.]}]}));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let guard = || {
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
        };
        let primary =
            EmbeddingClient::new(&endpoint, "key".into(), "primary".into(), Some(2), guard())
                .unwrap();
        let backup = EmbeddingClient::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "other".into(),
            "backup".into(),
            Some(2),
            guard(),
        )
        .unwrap();
        let client = UniversalEmbeddingClient::new(primary, Some(backup)).unwrap();
        let result = client.embed(&["tea".into()]).unwrap();
        assert!(!result.used_backup);
        assert_eq!(result.model, "primary");
        server.join().unwrap();
        assert_eq!(
            listener.accept().err().unwrap().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn custom_headers_reject_injection_and_framing_overrides() {
        let make = || {
            EmbeddingClient::new(
                "https://example.test/v1",
                "key".into(),
                "embed".into(),
                None,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll),
            )
            .unwrap()
        };
        for headers in [
            json!({"HOST":"other.test"}),
            json!({"content-length":"0"}),
            json!({"x-test":"secret\r\nHost: other.test"}),
            json!({"x-test":42}),
            json!({"bad name":"value"}),
        ] {
            let error = make()
                .with_headers(headers.as_object().unwrap())
                .err()
                .unwrap();
            assert!(!error.contains("secret"));
        }
        assert!(
            make()
                .with_headers(json!({"x-tenant":"tenant-a"}).as_object().unwrap())
                .is_ok()
        );
    }
    #[test]
    fn unsupported_dimensions_retry_uses_same_model_and_checks_final_dimension() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in [
                (
                    "400 Bad Request",
                    json!({"error":{"param":"dimensions","code":"unsupported_parameter"}}),
                ),
                ("200 OK", json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(split) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..split]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap();
                        if bytes.len() >= split + 4 + length {
                            requests.push(
                                serde_json::from_slice::<Value>(
                                    &bytes[split + 4..split + 4 + length],
                                )
                                .unwrap(),
                            );
                            break;
                        }
                    }
                }
                let body = body.to_string();
                write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            requests
        });
        let client = EmbeddingClient::new(
            &endpoint,
            "key".into(),
            "embed".into(),
            Some(2),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        assert_eq!(client.embed(&["tea".into()]).unwrap(), vec![vec![1., 0.]]);
        let requests = server.join().unwrap();
        assert_eq!(requests[0]["dimensions"], 2);
        assert!(requests[1].get("dimensions").is_none());
        assert_eq!(requests[0]["model"], requests[1]["model"]);
        assert_eq!(requests[0]["input"], requests[1]["input"]);
        assert!(
            EmbeddingClient::decode(
                &json!({"data":[{"index":0,"embedding":[1.,0.,0.]}]}),
                1,
                Some(2)
            )
            .is_err()
        );
    }
    #[test]
    fn dimensions_rejection_requires_explicit_evidence() {
        for message in [
            "Dimensions is not supported",
            "unknown parameter: dimensions",
            "Changing output dimensions will lead to invalid results",
        ] {
            assert!(EmbeddingClient::dimensions_unsupported(
                &json!({"error":{"message":message}})
            ));
        }
        assert!(EmbeddingClient::dimensions_unsupported(
            &json!({"param":"dimensions","code":"unrecognized_parameter"})
        ));
        for body in [
            json!({"error":{"message":"invalid API key"}}),
            json!({"error":{"param":"input","code":"unsupported"}}),
            json!({"error":{"param":"dimensions","code":"invalid_value"}}),
        ] {
            assert!(!EmbeddingClient::dimensions_unsupported(&body));
        }
    }
    #[test]
    fn real_http_request_and_response_roundtrip() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"data":[{"index":0,"embedding":[1.,0.]}]}));
        let client = EmbeddingClient::new(
            &format!("{endpoint}/v1"),
            "test-secret".into(),
            "test-embed".into(),
            Some(2),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        assert_eq!(client.embed(&["上海".into()]).unwrap(), vec![vec![1., 0.]]);
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/embeddings"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "test-embed");
        assert_eq!(body["dimensions"], 2);
        assert_eq!(body["input"][0], "上海");
    }
    #[test]
    fn response_order_dimension_and_integrity_are_checked() {
        let response =
            json!({"data":[{"index":1,"embedding":[0.,1.]},{"index":0,"embedding":[1.,0.]}]});
        assert_eq!(
            EmbeddingClient::decode(&response, 2, Some(2)).unwrap(),
            vec![vec![1., 0.], vec![0., 1.]]
        );
        assert!(EmbeddingClient::decode(&response, 1, Some(2)).is_err());
        assert!(EmbeddingClient::decode(&response, 2, Some(3)).is_err());
        assert!(
            EmbeddingClient::decode(
                &json!({"data":[{"index":0,"embedding":[1.]},{"index":0,"embedding":[1.]}]}),
                2,
                None
            )
            .is_err()
        );
    }
}
