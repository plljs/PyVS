//! Native vLLM KV prefill HTTP path from MemOS llms/vllm.py.
use poem_sandbox::NetworkGuard;
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;
pub struct VllmPrefillClient {
    endpoint: Url,
    key: String,
    model: String,
    guard: NetworkGuard,
    headers: reqwest::header::HeaderMap,
    timeout: Duration,
}
impl VllmPrefillClient {
    pub fn new(
        base: &str,
        key: String,
        model: String,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let mut endpoint = Url::parse(base).map_err(|_| "invalid vLLM endpoint")?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || model.trim().is_empty()
        {
            return Err("invalid vLLM endpoint or model".into());
        }
        let path = endpoint.path().trim_end_matches('/');
        if !path.ends_with("/chat/completions") {
            endpoint.set_path(&format!("{path}/chat/completions"));
        }
        guard
            .check_url(endpoint.as_str())
            .map_err(|error| error.to_string())?;
        Ok(Self {
            endpoint,
            key: if key.is_empty() { "dummy".into() } else { key },
            model,
            guard,
            headers: reqwest::header::HeaderMap::new(),
            timeout: Duration::from_secs(30),
        })
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, String> {
        if timeout.is_zero() {
            return Err("vLLM timeout must be positive".into());
        }
        self.timeout = timeout;
        Ok(self)
    }
    pub fn with_headers(
        mut self,
        headers: &serde_json::Map<String, Value>,
    ) -> Result<Self, String> {
        let mut parsed = reqwest::header::HeaderMap::new();
        for (name, value) in headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| "invalid vLLM header name")?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err("vLLM transport header cannot be overridden".into());
            }
            let value = reqwest::header::HeaderValue::from_str(
                value.as_str().ok_or("vLLM header must be a string")?,
            )
            .map_err(|_| "invalid vLLM header value")?;
            parsed.insert(name, value);
        }
        self.headers = parsed;
        Ok(self)
    }
    pub fn prefill(&self, text: &str) -> Result<String, String> {
        let messages = json!([{"role":"system","content":format!("Below is some information about the user.\n{text}")}]);
        self.prefill_messages(&messages)
    }
    /// Match Python `VLLMLLM.build_vllm_kv_cache`: build and return the prompt
    /// even when server-side prefill fails. The server owns the actual KV
    /// cache; prefill is a best-effort optimization and Python logs failures.
    pub fn prefill_cache(&self, text: &str) -> Result<String, String> {
        let prompt = format!("System: Below is some information about the user.\n{text}");
        if prompt.trim().is_empty() {
            return Err("vLLM prefill prompt is empty".into());
        }
        let _ = self.prefill(text);
        Ok(prompt)
    }
    pub fn prefill_input(&self, input: &Value) -> Result<String, String> {
        if let Some(text) = input.as_str() {
            return self.prefill(text);
        }
        let rows = input
            .as_array()
            .ok_or("vLLM input must be text or a list")?;
        if rows.is_empty() {
            return Err("vLLM prefill prompt is empty".into());
        }
        if rows.iter().all(Value::is_string) {
            return self.prefill(
                &rows
                    .iter()
                    .map(|row| row.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        self.prefill_messages(input)
    }
    pub fn prefill_messages(&self, messages: &Value) -> Result<String, String> {
        let rows = messages.as_array().ok_or("vLLM messages must be a list")?;
        let mut parts = Vec::new();
        for row in rows {
            let role = row["role"].as_str().ok_or("vLLM role must be a string")?;
            let content = row["content"]
                .as_str()
                .ok_or("vLLM content must be a string")?;
            let mut characters = role.chars();
            let role = characters
                .next()
                .map(|first| {
                    first.to_uppercase().collect::<String>() + &characters.as_str().to_lowercase()
                })
                .unwrap_or_default();
            parts.push(format!("{role}: {content}"));
        }
        let prompt = parts.join("\n");
        if prompt.trim().is_empty() {
            return Err("vLLM prefill prompt is empty".into());
        }
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|error| error.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(self.endpoint.as_str()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid vLLM proxy")?);
        }
        let client = builder
            .build()
            .map_err(|_| "vLLM HTTP initialization failed")?;
        let body = json!({"model":self.model,"messages":messages,"max_tokens":2,"temperature":0.0,"top_p":1.0});
        let response = client
            .post(self.endpoint.clone())
            .bearer_auth(&self.key)
            .headers(self.headers.clone())
            .json(&body)
            .send()
            .map_err(|_| "vLLM prefill request failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "vLLM prefill returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let response: Value = response.json().map_err(|_| "invalid vLLM prefill JSON")?;
        if response["choices"]
            .as_array()
            .is_none_or(|rows| rows.is_empty())
            || response.get("error").is_some()
        {
            return Err("vLLM prefill response has no completion".into());
        }
        Ok(prompt)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_http_prefill_sends_upstream_parameters() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"choices":[{"message":{"content":"ok"}}]}));
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let client = VllmPrefillClient::new(
            &format!("{endpoint}/v1"),
            "test".into(),
            "model".into(),
            guard,
        )
        .unwrap()
        .with_headers(json!({"x-memos-test":"enabled"}).as_object().unwrap())
        .unwrap();
        assert!(client.prefill_input(&json!([])).is_err());
        assert_eq!(
            client.prefill_input(&json!(["tea", "coffee"])).unwrap(),
            "System: Below is some information about the user.\ntea coffee"
        );
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/chat/completions"));
        assert!(request.to_lowercase().contains("x-memos-test: enabled"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["max_tokens"], 2);
        assert_eq!(body["temperature"], 0.0);
        assert_eq!(body["messages"][0]["role"], "system");
    }
    #[test]
    fn missing_completion_is_not_a_successful_cache_prefill() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"error":{"message":"failed"}}));
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let client =
            VllmPrefillClient::new(&endpoint, String::new(), "model".into(), guard).unwrap();
        assert!(client.prefill("tea").unwrap_err().contains("no completion"));
        server.join().unwrap();
    }
    #[test]
    fn activation_cache_keeps_prompt_when_server_prefill_is_unavailable() {
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let client = VllmPrefillClient::new(
            "http://127.0.0.1:1/v1",
            String::new(),
            "model".into(),
            guard,
        )
        .unwrap();
        assert_eq!(
            client.prefill_cache("tea").unwrap(),
            "System: Below is some information about the user.\ntea"
        );
    }
}
