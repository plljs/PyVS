//! Guarded native MemOS Ollama HTTP execution and incremental NDJSON streaming.
use poem_config::memos_llm::{LlmConfigFactory, ProviderConfig};
use poem_i18n::{t, t_with_params};
use poem_memory::{memos_ollama::Overrides, memos_openai::Completion};
use serde_json::{Value, json};
pub struct OllamaLlm {
    config: LlmConfigFactory,
    endpoint: reqwest::Url,
    guard: poem_sandbox::NetworkGuard,
    timeout: std::time::Duration,
    initialized: std::sync::Once,
}
impl OllamaLlm {
    pub fn model_name(&self) -> &str {
        &self.config.common.model_name_or_path
    }
    fn headers(&self) -> Result<reqwest::header::HeaderMap, String> {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(values) = &self.config.common.default_headers {
            for (name, value) in values {
                if ["host", "content-length", "transfer-encoding", "connection"]
                    .contains(&name.to_ascii_lowercase().as_str())
                {
                    return Err(t("cli.memosOllamaRuntime.unsafeHeader"));
                }
                headers.insert(
                    reqwest::header::HeaderName::from_bytes(name.as_bytes())
                        .map_err(|_| t("cli.memosOllamaRuntime.invalidHeaderName"))?,
                    reqwest::header::HeaderValue::from_str(
                        value
                            .as_str()
                            .ok_or(t("cli.memosOllamaRuntime.headerMustBeText"))?,
                    )
                    .map_err(|_| t("cli.memosOllamaRuntime.invalidHeaderValue"))?,
                );
            }
        }
        Ok(headers)
    }
    pub fn generate_stream(
        &self,
        messages: &Value,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        let ProviderConfig::Ollama(provider) = &self.config.provider else {
            return Err(t("cli.memosOllamaRuntime.configRequired"));
        };
        // Validate tools/options before image downloads or model initialization.
        if messages
            .as_array()
            .is_none_or(|messages| messages.is_empty())
        {
            return Err(t("cli.memosOllamaRuntime.messagesNotNonEmpty"));
        }
        poem_memory::memos_ollama::request_body(
            &self.config.common,
            provider,
            &json!([{"role":"user","content":""}]),
            overrides,
            true,
        )?;
        let messages = self.resolve_images(messages)?;
        let body = poem_memory::memos_ollama::request_body(
            &self.config.common,
            provider,
            &messages,
            overrides,
            true,
        )?;
        let headers = self.headers()?;
        let client = self.client_for(self.endpoint.as_str())?;
        self.initialized.call_once(|| {
            if self.ensure_model(&client, &headers).is_err() {
                tracing::warn!("{}", t("cli.log.ollamaAvailabilityFailed"));
            }
        });
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .post(self.endpoint.clone())
            .headers(headers)
            .json(&body)
            .send()
            .map_err(|_| t("cli.memosOllamaRuntime.streamRequestFailed"))?;
        if !response.status().is_success() {
            return Err(t_with_params(
                "cli.memosOllamaRuntime.streamHttp",
                &[("status", response.status().as_u16().to_string().as_str())],
            ));
        }
        use std::io::{BufRead, Read};
        let mut reader = std::io::BufReader::new(response);
        let mut state =
            poem_memory::memos_ollama::StreamState::new(self.config.common.remove_think_prefix);
        loop {
            let mut bytes = Vec::new();
            let count = reader
                .by_ref()
                .take(1024 * 1024 + 1)
                .read_until(b'\n', &mut bytes)
                .map_err(|_| t("cli.memosOllamaRuntime.streamReadFailed"))?;
            if count == 0 {
                break;
            }
            if bytes.len() > 1024 * 1024 {
                return Err(t("cli.memosOllamaRuntime.streamLineTooLarge"));
            }
            let line = std::str::from_utf8(&bytes)
                .map_err(|_| t("cli.memosOllamaRuntime.streamNotUtf8"))?
                .trim();
            if line.is_empty() {
                continue;
            }
            let chunk: Value = serde_json::from_str(line)
                .map_err(|_| t("cli.memosOllamaRuntime.invalidStreamJson"))?;
            for text in state.push(&chunk)? {
                if !emit(&text) {
                    return Err(t("cli.memosOllamaRuntime.streamCanceled"));
                }
            }
            if state.finished() {
                return Ok(());
            }
        }
        Err(t("cli.memosOllamaRuntime.streamEndedEarly"))
    }
    fn client_for(&self, url: &str) -> Result<reqwest::blocking::Client, String> {
        self.guard.check_url(url).map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(url) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy).map_err(|_| t("cli.memosOllamaRuntime.invalidProxy"))?,
            );
        }
        builder
            .build()
            .map_err(|_| t("cli.memosOllamaRuntime.clientCreationFailed"))
    }
    fn download_image(&self, url: &str) -> Result<String, String> {
        let parsed =
            reqwest::Url::parse(url).map_err(|_| t("cli.memosOllamaRuntime.invalidImageUrl"))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(t("cli.memosOllamaRuntime.unsupportedImageUrl"));
        }
        // No model credentials/default headers are sent to image hosts.
        let response = self
            .client_for(url)?
            .get(parsed)
            .send()
            .map_err(|_| t("cli.memosOllamaRuntime.imageDownloadFailed"))?;
        if !response.status().is_success() {
            return Err(t_with_params(
                "cli.memosOllamaRuntime.imageHttp",
                &[("status", response.status().as_u16().to_string().as_str())],
            ));
        }
        const LIMIT: u64 = 10 * 1024 * 1024;
        if response.content_length().is_some_and(|size| size > LIMIT) {
            return Err(t("cli.memosOllamaRuntime.imageTooLarge"));
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        response
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| t("cli.memosOllamaRuntime.imageBodyFailed"))?;
        if bytes.len() as u64 > LIMIT {
            return Err(t("cli.memosOllamaRuntime.imageTooLarge"));
        }
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            return Err(t("cli.memosOllamaRuntime.unsupportedImageFormat"));
        };
        use base64::Engine;
        let data = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        poem_memory::memos_image_reader::validate_data_url(&data)?;
        Ok(data)
    }
    fn resolve_images(&self, messages: &Value) -> Result<Value, String> {
        let mut messages = messages.clone();
        let mut cache = std::collections::BTreeMap::<String, String>::new();
        for message in messages
            .as_array_mut()
            .ok_or(t("cli.memosOllamaRuntime.messagesNotList"))?
        {
            let Some(parts) = message["content"].as_array_mut() else {
                continue;
            };
            for part in parts {
                if part["type"] != "image_url" {
                    continue;
                }
                let source = poem_memory::memos_image_reader::source(part)?;
                let url = source["url"]
                    .as_str()
                    .ok_or(t("cli.memosOllamaRuntime.imageUrlMissing"))?;
                if url.starts_with("data:image/") {
                    continue;
                }
                let data = if let Some(data) = cache.get(url) {
                    data.clone()
                } else {
                    let data = self.download_image(url)?;
                    cache.insert(url.to_owned(), data.clone());
                    data
                };
                part["image_url"] = json!({"url":data,"detail":source["detail"]});
            }
        }
        Ok(messages)
    }

    pub fn new(
        config: LlmConfigFactory,
        guard: poem_sandbox::NetworkGuard,
        timeout: std::time::Duration,
    ) -> Result<Self, String> {
        let ProviderConfig::Ollama(provider) = &config.provider else {
            return Err(t("cli.memosOllamaRuntime.configRequired"));
        };
        let mut endpoint = reqwest::Url::parse(&provider.api_base)
            .map_err(|_| t("cli.memosOllamaRuntime.invalidApiBase"))?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(t("cli.memosOllamaRuntime.unsupportedApiBase"));
        }
        endpoint.set_path("/api/chat");
        guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            config,
            endpoint,
            guard,
            timeout,
            initialized: std::sync::Once::new(),
        })
    }
    fn ensure_model(
        &self,
        client: &reqwest::blocking::Client,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<(), String> {
        let model = if self.config.common.model_name_or_path.is_empty() {
            "llama3.1:latest"
        } else {
            &self.config.common.model_name_or_path
        };
        let mut url = self.endpoint.clone();
        url.set_path("/api/tags");
        self.guard
            .check_url(url.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .get(url.clone())
            .headers(headers.clone())
            .send()
            .map_err(|_| t("cli.memosOllamaRuntime.modelListFailed"))?;
        if !response.status().is_success() {
            return Err(t("cli.memosOllamaRuntime.modelListHttpFailure"));
        }
        let response: Value = response
            .json()
            .map_err(|_| t("cli.memosOllamaRuntime.invalidModelList"))?;
        let models = response["models"]
            .as_array()
            .ok_or(t("cli.memosOllamaRuntime.invalidModelList"))?;
        if models.iter().any(|entry| {
            entry["model"].as_str() == Some(model) || entry["name"].as_str() == Some(model)
        }) {
            return Ok(());
        }
        url.set_path("/api/pull");
        self.guard
            .check_url(url.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .post(url)
            .headers(headers.clone())
            .json(&serde_json::json!({"model":model,"stream":false}))
            .send()
            .map_err(|_| t("cli.memosOllamaRuntime.modelPullFailed"))?;
        if !response.status().is_success() {
            return Err(t("cli.memosOllamaRuntime.modelPullHttpFailure"));
        }
        let response: Value = response
            .json()
            .map_err(|_| t("cli.memosOllamaRuntime.invalidPullResponse"))?;
        if response.get("error").is_some() || response["status"] != "success" {
            return Err(t("cli.memosOllamaRuntime.modelPullIncomplete"));
        }
        Ok(())
    }
    pub fn generate(&self, messages: &Value, overrides: &Overrides) -> Result<Completion, String> {
        let ProviderConfig::Ollama(provider) = &self.config.provider else {
            return Err(t("cli.memosOllamaRuntime.configRequired"));
        };
        let messages = self.resolve_images(messages)?;
        let mut body = poem_memory::memos_ollama::request_body(
            &self.config.common,
            provider,
            &messages,
            overrides,
            false,
        )?;
        let model = body["model"]
            .as_str()
            .expect("native Ollama request contains its resolved model")
            .to_string();
        if let Some(tools) = body.get_mut("tools") {
            crate::memos_llm_factory::adapt_memory_tool_descriptions(&model, tools);
        }
        let headers = self.headers()?;
        let client = self.client_for(self.endpoint.as_str())?;
        self.initialized.call_once(|| {
            if self.ensure_model(&client, &headers).is_err() {
                tracing::warn!("{}", t("cli.log.ollamaAvailabilityFailed"));
            }
        });
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let response = client
            .post(self.endpoint.clone())
            .headers(headers)
            .json(&body)
            .send()
            .map_err(|_| t("cli.memosOllamaRuntime.chatRequestFailed"))?;
        if !response.status().is_success() {
            return Err(t_with_params(
                "cli.memosOllamaRuntime.chatHttp",
                &[("status", response.status().as_u16().to_string().as_str())],
            ));
        }
        let response: Value = response
            .json()
            .map_err(|_| t("cli.memosOllamaRuntime.invalidChatResponse"))?;
        poem_memory::memos_ollama::parse_response(&response, self.config.common.remove_think_prefix)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_chat_http_uses_ollama_contract_and_reasoning() {
        for selected in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            let (base, server) = crate::memos_openai_runtime::tests::server_sequence(vec![
                (200, json!({"models":[{"model":selected}]})),
                (
                    200,
                    json!({"message":{"content":"answer","thinking":"reason"},"done":true}),
                ),
            ]);
            let config=LlmConfigFactory::parse(&json!({"backend":"ollama","config":{"model_name_or_path":selected,"api_base":base,"enable_thinking":true}}),&Default::default()).unwrap();
            let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests();
            let client = crate::memos_llm_factory::ModelLlm::Ollama(
                OllamaLlm::new(config, guard, std::time::Duration::from_secs(5)).unwrap(),
            );
            assert_eq!(
            client
                .generate_for_operation("init",
                    &json!([{"role":"user","content":"hello"}]),
                    &poem_memory::memos_openai::Overrides {
                        max_tokens: Some(123),
                        model: Some("ignored-model-override".into()),
                        tools: Some(json!([{"type":"function","function":{"name":"Read","description":"Native Ollama read","strict":false,"parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"],"additionalProperties":false}}}])),
                        ..Default::default()
                    }
                )
                .unwrap(),
            Completion::Text("<think>reason</think>answer".into())
        );
            let request = server.join().unwrap();
            assert!(request.starts_with("POST /api/chat "));
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], selected);
            let source = match selected {
                "gpt-6.1-sol" => "gpt/codex-rs/tui/prompt_for_init_command.md",
                "claude-sonnet-4-5" => "claude/system-prompts/agent-prompt-claude-md-creation.md",
                _ => "generic/packages/opencode/src/command/template/initialize.txt",
            };
            assert!(
                body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains(source)
            );
            assert!(
                !body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("ignored-model-override")
            );
            let function = &body["tools"][0]["function"];
            assert!(function["description"].as_str().unwrap().contains(&format!(
                "[PoemAI tool guidance: {}]",
                poem_agent::builtin_prompts::family(selected)
            )));
            assert_eq!(function["parameters"]["required"], json!(["file_path"]));
            assert_eq!(function["parameters"]["additionalProperties"], false);
            assert_eq!(function["strict"], false);
            assert_eq!(body["options"]["num_predict"], 123);
            assert_eq!(body["stream"], false);
            assert_eq!(body["think"], true);
        }
    }
}

#[cfg(test)]
mod pull_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_model_pulls_once_and_repeated_generation_skips_initialization() {
        let (base, server) = crate::memos_openai_runtime::tests::server_sequence(vec![
            (200, json!({"models":[]})),
            (200, json!({"status":"success"})),
            (200, json!({"message":{"content":"first"},"done":true})),
            (200, json!({"message":{"content":"second"},"done":true})),
        ]);
        let config=LlmConfigFactory::parse(&json!({"backend":"ollama","config":{"model_name_or_path":"missing-model","api_base":base}}),&Default::default()).unwrap();
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        let client = OllamaLlm::new(config, guard, std::time::Duration::from_secs(5)).unwrap();
        let messages = json!([{"role":"user","content":"hello"}]);
        assert_eq!(
            client.generate(&messages, &Default::default()).unwrap(),
            Completion::Text("first".into())
        );
        assert_eq!(
            client.generate(&messages, &Default::default()).unwrap(),
            Completion::Text("second".into())
        );
        assert!(server.join().unwrap().starts_with("POST /api/chat "));
    }
}
#[cfg(test)]
mod vision_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn inline_vision_adapter_http_uses_native_images_array() {
        let (base, server) = crate::memos_openai_runtime::tests::server_sequence(vec![
            (200, json!({"models":[{"model":"vision"}]})),
            (
                200,
                json!({"message":{"content":"{\"summary\":\"actual image description\"}"},"done":true}),
            ),
        ]);
        let config = LlmConfigFactory::parse(
            &json!({"backend":"ollama","config":{"model_name_or_path":"vision","api_base":base}}),
            &Default::default(),
        )
        .unwrap();
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let messages = poem_memory::memos_image_reader::messages(
            &json!({"image_url":{"url":format!("data:image/png;base64,{data}"),"detail":"auto"}}),
            &["context".into()],
            None,
        )
        .unwrap();
        let client = OllamaLlm::new(
            config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        let Completion::Text(response) = client.generate(&messages, &Default::default()).unwrap()
        else {
            panic!("vision adapter returned tool calls");
        };
        let result = poem_memory::memos_image_reader::parse_analysis(&response).unwrap();
        assert_eq!(
            result["memory list"][0]["value"],
            "actual image description"
        );
        let request = server.join().unwrap();
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["messages"][0]["images"], json!([data]));
        assert!(
            body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("context")
        );
    }
}
#[cfg(test)]
mod remote_vision_tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    #[test]
    fn remote_images_download_once_without_model_credentials() {
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let image_url = format!("http://{}/image.png", listener.local_addr().unwrap());
        let image_server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).as_bytes()).unwrap();
            socket.write_all(&bytes).unwrap();
            String::from_utf8(request).unwrap()
        });
        let (base, server) = crate::memos_openai_runtime::tests::server_sequence(vec![
            (200, json!({"models":[{"model":"vision"}]})),
            (
                200,
                json!({"message":{"content":"description"},"done":true}),
            ),
        ]);
        let config=LlmConfigFactory::parse(&json!({"backend":"ollama","config":{"model_name_or_path":"vision","api_base":base,"default_headers":{"authorization":"Bearer model-secret"}}}),&Default::default()).unwrap();
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        let client = OllamaLlm::new(config, guard, std::time::Duration::from_secs(5)).unwrap();
        let image = json!({"type":"image_url","image_url":{"url":image_url}});
        let result=client.generate(&json!([{"role":"user","content":[{"type":"text","text":"describe"},image.clone(),image]}]),&Default::default()).unwrap();
        assert_eq!(result, Completion::Text("description".into()));
        let image_request = image_server.join().unwrap();
        assert!(!image_request.to_lowercase().contains("authorization"));
        assert!(!image_request.contains("model-secret"));
        let request = server.join().unwrap();
        assert!(request.contains("model-secret"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["messages"][0]["images"], json!([data, data]));
    }

    fn assert_image_download_rejected(status: u16, body: Vec<u8>, expected: &str) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let image_url = format!("http://{}/image", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            let reason = if status == 302 { "Found" } else { "OK" };
            socket.write_all(format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).unwrap();
            socket.write_all(&body).unwrap();
        });
        let config = LlmConfigFactory::parse(
            &json!({"backend":"ollama","config":{"model_name_or_path":"vision","api_base":"http://127.0.0.1:11434"}}),
            &Default::default(),
        ).unwrap();
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        let client = OllamaLlm::new(config, guard, std::time::Duration::from_secs(5)).unwrap();
        let result = client.generate(
            &json!([{"role":"user","content":[{"type":"image_url","image_url":{"url":image_url}}]}]),
            &Default::default(),
        );
        assert!(result.unwrap_err().contains(expected));
        server.join().unwrap();
    }

    #[test]
    fn remote_image_over_limit_is_rejected_without_model_request() {
        assert_image_download_rejected(200, vec![0x41; 10 * 1024 * 1024 + 1], "exceeds 10 MiB");
    }

    #[test]
    fn remote_image_with_invalid_signature_is_rejected() {
        assert_image_download_rejected(
            200,
            b"not an image".to_vec(),
            "unsupported Ollama downloaded image format",
        );
    }

    #[test]
    fn remote_image_redirect_is_not_followed() {
        assert_image_download_rejected(302, Vec::new(), "Ollama image HTTP 302");
    }
}
#[cfg(test)]
mod stream_http_tests {
    use super::*;
    use std::io::{Read, Write};
    pub(super) fn server(payload: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut last = String::new();
            for body in [
                json!({"models":[{"model":"stream-model"}]}).to_string(),
                payload,
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 1024];
                while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                    let count = socket.read(&mut buffer).unwrap();
                    if count == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let split = bytes
                    .windows(4)
                    .position(|part| part == b"\r\n\r\n")
                    .unwrap()
                    + 4;
                let header = String::from_utf8_lossy(&bytes[..split]);
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while bytes.len() < split + length {
                    let count = socket.read(&mut buffer).unwrap();
                    if count == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..count]);
                }
                last = String::from_utf8(bytes).unwrap();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).unwrap();
                for part in body.as_bytes().chunks(7) {
                    if socket.write_all(part).is_err() {
                        break;
                    }
                }
            }
            last
        });
        (base, handle)
    }
    pub(super) fn client(base: &str, remove: bool) -> OllamaLlm {
        let config=LlmConfigFactory::parse(&json!({"backend":"ollama","config":{"model_name_or_path":"stream-model","api_base":base,"remove_think_prefix":remove}}),&Default::default()).unwrap();
        OllamaLlm::new(
            config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(5),
        )
        .unwrap()
    }
    #[test]
    fn actual_ndjson_stream_balances_unicode_reasoning_and_requires_done() {
        for (remove, expected) in [(false, "<think>思考😀</think>回答"), (true, "回答")] {
            let payload = [
                json!({"message":{"thinking":"思考😀"},"done":false}),
                json!({"message":{"content":"回答"},"done":false}),
                json!({"done":true}),
            ]
            .into_iter()
            .map(|chunk| chunk.to_string() + "\n")
            .collect::<String>();
            let (base, server) = server(payload);
            let client = crate::memos_llm_factory::ModelLlm::Ollama(client(&base, remove));
            let mut output = String::new();
            client
                .generate_stream_for_operation(
                    "init",
                    &json!([{"role":"user","content":"hello"}]),
                    &poem_memory::memos_openai::Overrides {
                        model: Some("gpt-6.1-sol".into()),
                        ..Default::default()
                    },
                    &mut |text| {
                        output.push_str(text);
                        true
                    },
                )
                .unwrap();
            assert_eq!(output, expected);
            let request = server.join().unwrap();
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["stream"], true);
            assert_eq!(body["model"], "gpt-6.1-sol");
            assert!(
                body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("gpt/codex-rs/tui/prompt_for_init_command.md")
            );
        }
        let (base, server) =
            server(json!({"message":{"content":"partial"},"done":false}).to_string() + "\n");
        assert!(
            client(&base, false)
                .generate_stream(
                    &json!([{"role":"user","content":"hello"}]),
                    &Default::default(),
                    &mut |_| true
                )
                .unwrap_err()
                .contains("before completion")
        );
        server.join().unwrap();
    }
}
#[cfg(test)]
mod stream_failure_tests {
    use super::*;
    #[test]
    fn malformed_chunks_and_cancellation_are_explicit() {
        for (payload, expected, cancel) in [
            ("not-json\n".to_owned(), "invalid Ollama stream JSON", false),
            (
                json!({"error":"model unavailable"}).to_string() + "\n",
                "model error",
                false,
            ),
            (
                json!({"message":{"content":"partial"},"done":false}).to_string() + "\n",
                "canceled",
                true,
            ),
            ("x".repeat(1024 * 1024 + 1) + "\n", "exceeds 1 MiB", false),
        ] {
            let (base, handle) = super::stream_http_tests::server(payload);
            let mut pieces = 0;
            let error = super::stream_http_tests::client(&base, false)
                .generate_stream(
                    &json!([{"role":"user","content":"hello"}]),
                    &Default::default(),
                    &mut |_| {
                        pieces += 1;
                        !cancel
                    },
                )
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert_eq!(pieces, usize::from(cancel));
            handle.join().unwrap();
        }
    }
}
