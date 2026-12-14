//! MemOS HTTP BGE wire protocol and score mapping (Apache-2.0 adaptation).
use poem_sandbox::NetworkGuard;
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};

pub struct HttpBgeReranker {
    endpoint: reqwest::Url,
    guard: NetworkGuard,
    pub model: String,
    pub timeout: Duration,
    pub headers: reqwest::header::HeaderMap,
    pub boost_weights: HashMap<String, f64>,
    pub boost_default: f64,
    pub max_query_tokens: Option<usize>,
    pub concate_len: Option<usize>,
    pub rerank_source: Option<String>,
    pub strategy: Option<super::memos_reranker_strategy::Strategy>,
}

impl HttpBgeReranker {
    pub fn new(endpoint: &str, guard: NetworkGuard) -> Result<Self, String> {
        let endpoint = reqwest::Url::parse(endpoint).map_err(|_| "invalid reranker URL")?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("invalid reranker endpoint".into());
        }
        guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            endpoint,
            guard,
            model: "bge-reranker-v2-m3".into(),
            timeout: Duration::from_secs(10),
            headers: Default::default(),
            boost_weights: HashMap::from([
                ("user_id".into(), 0.5),
                ("tags".into(), 0.2),
                ("session_id".into(), 0.3),
            ]),
            boost_default: 0.0,
            max_query_tokens: None,
            concate_len: None,
            rerank_source: None,
            strategy: None,
        })
    }

    /// Strict execution; callers may select the upstream best-effort wrapper below.
    pub fn try_rerank(
        &self,
        query: &str,
        items: &[Value],
        top_k: usize,
        priority: Option<&Value>,
    ) -> Result<Vec<(Value, f64)>, String> {
        if top_k == 0 || items.is_empty() {
            return Ok(vec![]);
        }
        if let Some(strategy) = self.strategy {
            let prepared = strategy.prepare(items);
            if prepared.documents.is_empty() {
                return Ok(vec![]);
            }
            let body = self.request(&self.prepare_query(query)?, &prepared.documents)?;
            if let Some(rows) = body.get("results").and_then(Value::as_array) {
                let scores = rows
                    .iter()
                    .filter_map(|row| {
                        row["index"]
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .map(|index| (index, row))
                    })
                    .map(|(index, row)| {
                        number(row.get("relevance_score").or_else(|| row.get("score")))
                            .map(|score| (index, score))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                return prepared.reconstruct(&scores, top_k);
            }
            // Upstream's aligned-data branch scores original memories, not expanded pairs.
            return self.map_scores(items, &body, top_k, priority);
        }
        let valid: Vec<_> = items
            .iter()
            .filter(|item| {
                self.rerank_source.is_some()
                    || item["memory"].as_str().is_some_and(|s| !s.is_empty())
            })
            .cloned()
            .collect();
        if valid.is_empty() {
            return Ok(vec![]);
        }
        let query = self.prepare_query(query)?;
        let documents: Vec<_> = valid.iter().map(|item| self.document(item)).collect();
        let body = self.request(&query, &documents)?;
        self.map_scores(&valid, &body, top_k, priority)
    }

    fn request(&self, query: &str, documents: &[String]) -> Result<Value, String> {
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(self.endpoint.as_str()) {
            builder =
                builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid reranker proxy")?);
        }
        let response = builder
            .build()
            .map_err(|_| "reranker client initialization failed")?
            .post(self.endpoint.clone())
            .headers(self.headers.clone())
            .json(&json!({"model":self.model,"query":query,"documents":documents}))
            .send()
            .map_err(|_| "reranker request failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "reranker returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let body: Value = response
            .json()
            .map_err(|_| "invalid reranker response JSON")?;
        Ok(body)
    }

    fn prepare_query(&self, query: &str) -> Result<String, String> {
        if self
            .max_query_tokens
            .is_some_and(|max| max > 0 && query.chars().count() > max)
        {
            let half = self
                .concate_len
                .ok_or("concate_len required for query truncation")?
                / 2;
            let chars: Vec<_> = query.chars().collect();
            // Python [-0:] means the whole query, rather than an empty suffix.
            let tail = if half == 0 {
                0
            } else {
                chars.len().saturating_sub(half)
            };
            return Ok(format!(
                "{}\n{}",
                chars.iter().take(half).collect::<String>(),
                chars[tail..].iter().collect::<String>()
            ));
        }
        Ok(query.into())
    }

    fn document(&self, item: &Value) -> String {
        let memory = strip_tag(item["memory"].as_str().unwrap_or(""));
        let Some(fields) = &self.rerank_source else {
            return memory.into();
        };
        let mut found = false;
        let mut content = String::new();
        for field in fields.split(',') {
            if let Some(source) = item["metadata"].get(field).filter(|v| !v.is_null()) {
                found = true;
                if let Some(messages) = source.as_array() {
                    for message in messages.iter().skip(messages.len().saturating_sub(10)) {
                        if let Some(text) = message["content"].as_str().filter(|s| !s.is_empty()) {
                            content.push_str(&format!(
                                "[{}]: {}\n",
                                message["chat_time"].as_str().unwrap_or(""),
                                text
                            ));
                            if content.chars().count() > 2048 {
                                break;
                            }
                        }
                    }
                }
                if content.chars().count() > 2048 {
                    break;
                }
            }
        }
        if found {
            format!("{memory}\n{content}")
        } else {
            String::new()
        }
    }

    /// Match upstream timed_with_status fallback on request/response failure.
    pub fn rerank(
        &self,
        query: &str,
        items: &[Value],
        top_k: usize,
        priority: Option<&Value>,
    ) -> Vec<(Value, f64)> {
        self.try_rerank(query, items, top_k, priority)
            .unwrap_or_else(|_| fallback(items, top_k))
    }

    pub fn map_scores(
        &self,
        items: &[Value],
        body: &Value,
        top_k: usize,
        priority: Option<&Value>,
    ) -> Result<Vec<(Value, f64)>, String> {
        let mut scored = Vec::new();
        if let Some(rows) = body.get("results") {
            for row in rows.as_array().ok_or("invalid reranker results")? {
                if let Some(index) = row["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n < items.len())
                {
                    let score = number(row.get("relevance_score").or_else(|| row.get("score")))?;
                    scored.push((
                        items[index].clone(),
                        self.boost(&items[index], score, priority),
                    ));
                }
            }
        } else if let Some(rows) = body.get("data") {
            let rows = rows.as_array().ok_or("invalid reranker data")?;
            for (index, item) in items.iter().enumerate() {
                let score = number(rows.get(index).and_then(|r| r.get("score")))?;
                scored.push((item.clone(), self.boost(item, score, priority)));
            }
        } else {
            return Ok(fallback(items, top_k));
        }
        if scored.iter().any(|(_, score)| !score.is_finite()) {
            return Err("nonfinite reranker score".into());
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(top_k);
        Ok(scored)
    }

    fn boost(&self, item: &Value, mut score: f64, priority: Option<&Value>) -> f64 {
        if let Some(fields) = priority.and_then(Value::as_object) {
            for (key, wanted) in fields {
                if resolve(item, key).is_some_and(|value| value_matches(value, wanted)) {
                    let weight = self
                        .boost_weights
                        .get(key)
                        .copied()
                        .unwrap_or(self.boost_default);
                    if weight != 0.0 {
                        score = (score * (1.0 + weight)).clamp(0.0, 1.0);
                    }
                }
            }
        }
        score
    }
}
fn fallback(items: &[Value], top_k: usize) -> Vec<(Value, f64)> {
    items
        .iter()
        .take(top_k)
        .cloned()
        .map(|item| (item, 0.0))
        .collect()
}
fn number(value: Option<&Value>) -> Result<f64, String> {
    match value {
        None => Ok(0.0),
        Some(Value::String(s)) => s.parse().map_err(|_| "invalid reranker score".into()),
        Some(v) => v.as_f64().ok_or_else(|| "invalid reranker score".into()),
    }
}
fn resolve<'a>(item: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some((head, tail)) = key.split_once('.') {
        return resolve(resolve(item, head)?, tail);
    }
    item.get(key)
        .filter(|v| !v.is_null())
        .or_else(|| item.get("metadata")?.get(key).filter(|v| !v.is_null()))
}
fn value_matches(value: &Value, wanted: &Value) -> bool {
    match (value.as_array(), wanted.as_array()) {
        (Some(values), Some(wants)) => wants.iter().any(|w| values.contains(w)),
        (Some(values), None) => values.contains(wanted),
        (None, Some(wants)) => wants.contains(value),
        _ => value == wanted,
    }
}
pub(crate) fn strip_tag(text: &str) -> &str {
    let trimmed = text.trim_start();
    if trimmed.starts_with('[') {
        if let Some(end) = trimmed.find(']') {
            return trimmed[end + 1..].trim_start();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_python_boost_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reranker-reference.json"
        ))
        .unwrap();
        let mut client = HttpBgeReranker::new(
            "https://example.com",
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll),
        )
        .unwrap();
        client.boost_default = 0.1;
        for case in fixture["boost"].as_array().unwrap() {
            let result = client.boost(
                &case["item"],
                case["score"].as_f64().unwrap(),
                Some(&case["priority"]),
            );
            assert!(
                (result - case["expected"].as_f64().unwrap()).abs() < 1e-12,
                "{case}"
            );
        }
    }
    #[test]
    fn response_shapes_boost_and_stable_order() {
        let guard = NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll);
        let reranker = HttpBgeReranker::new("https://example.com/rerank", guard).unwrap();
        let items = vec![
            json!({"memory":"a","metadata":{"user_id":"u","tags":["x"]}}),
            json!({"memory":"b"}),
            json!({"memory":"c"}),
        ];
        let priority = json!({"user_id":"u","tags":["x","z"]});
        let result = reranker.map_scores(&items, &json!({"results":[{"index":1,"score":0.7},{"index":0,"relevance_score":0.5},{"index":999,"score":1}]}), 3, Some(&priority)).unwrap();
        assert_eq!(result[0].0["memory"], "a");
        assert!((result[0].1 - 0.9).abs() < 1e-12);
        let aligned = reranker
            .map_scores(&items, &json!({"data":[{"score":"0.4"}]}), 3, None)
            .unwrap();
        assert_eq!(
            aligned.iter().map(|(_, s)| *s).collect::<Vec<_>>(),
            vec![0.4, 0.0, 0.0]
        );
        assert_eq!(aligned[1].0["memory"], "b");
        assert_eq!(strip_tag("  [date]  hello"), "hello");
        assert_eq!(strip_tag("  hello"), "  hello");
        assert_eq!(
            reranker.map_scores(&items, &json!({}), 1, None).unwrap()[0].1,
            0.0
        );
        assert!(
            reranker
                .map_scores(&items, &json!({"data":[{"score":"NaN"}]}), 1, None)
                .is_err()
        );
    }

    #[test]
    fn unicode_query_truncation_and_source_documents() {
        let mut client = HttpBgeReranker::new(
            "https://example.com",
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll),
        )
        .unwrap();
        client.max_query_tokens = Some(3);
        client.concate_len = Some(4);
        assert_eq!(client.prepare_query("甲乙丙丁戊").unwrap(), "甲乙\n丁戊");
        client.concate_len = Some(0);
        assert_eq!(client.prepare_query("甲乙丙丁戊").unwrap(), "\n甲乙丙丁戊");
        client.rerank_source = Some("sources".into());
        assert_eq!(client.document(&json!({"memory":"[date] memory","metadata":{"sources":[{"content":"hello","chat_time":"today"}]}})), "memory\n[today]: hello\n");
        assert_eq!(client.document(&json!({"memory":"memory"})), "");
    }

    #[test]
    fn actual_http_payload_and_failure_fallback() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let header_end = loop {
                let mut chunk = [0u8; 1024];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = String::from_utf8_lossy(&bytes[..header_end]).to_lowercase();
            let length: usize = headers
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            while bytes.len() < header_end + length {
                let mut chunk = [0u8; 1024];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let payload: Value =
                serde_json::from_slice(&bytes[header_end..header_end + length]).unwrap();
            assert_eq!(
                payload,
                json!({"model":"bge-reranker-v2-m3","query":"question","documents":["first","second"]})
            );
            let body = r#"{"results":[{"index":1,"relevance_score":0.9},{"index":0,"relevance_score":0.1}]}"#;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let reranker = HttpBgeReranker::new(&format!("http://{address}/rerank"), guard).unwrap();
        let items = vec![
            json!({"memory":"[tag] first"}),
            json!({"memory":""}),
            json!({"memory":"second"}),
        ];
        let result = reranker.try_rerank("question", &items, 2, None).unwrap();
        assert_eq!(result[0].0["memory"], "second");
        assert_eq!(result[1].0["memory"], "[tag] first");
        server.join().unwrap();
        // Listener has closed: best-effort fallback retains original unfiltered order.
        assert_eq!(
            reranker.rerank("question", &items, 2, None),
            fallback(&items, 2)
        );
        assert!(
            HttpBgeReranker::new(
                "https://example.com",
                NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
            )
            .is_err()
        );
    }
}
