//! Guarded native OpenAILLM nonstream HTTP execution shared by both frontends.
use poem_config::memos_llm::{LlmConfigFactory, ProviderConfig};
use poem_i18n::{t, t_with_params};
use poem_memory::memos_openai::{Completion, Overrides, parse_response, request_body};
use poem_sandbox::NetworkGuard;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Error {
    Configuration(String),
    Permission(String),
    RateLimit,
    Request(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Configuration(s) | Self::Permission(s) | Self::Request(s) => f.write_str(s),
            Self::RateLimit => f.write_str(&t("cli.memosOpenaiRuntime.rateLimitExceeded")),
        }
    }
}
impl std::error::Error for Error {}
struct Endpoint {
    url: reqwest::Url,
    key: String,
    headers: reqwest::header::HeaderMap,
    model: String,
}
pub struct OpenAiLlm {
    config: LlmConfigFactory,
    azure: bool,
    vllm: bool,
    responses: Option<poem_config::memos_llm::ResponsesConfig>,
    primary: Endpoint,
    backup: Option<Endpoint>,
    guard: NetworkGuard,
    timeout: Duration,
}
fn endpoint(
    base: &str,
    key: &str,
    model: &str,
    headers: Option<&serde_json::Map<String, Value>>,
    guard: &NetworkGuard,
) -> Result<Endpoint, Error> {
    let config = |text: &str| Error::Configuration(text.into());
    let mut url = reqwest::Url::parse(base)
        .map_err(|_| config(&t("cli.memosOpenaiRuntime.endpointParseInvalid")))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || key.is_empty()
        || model.trim().is_empty()
    {
        return Err(config(&t("cli.memosOpenaiRuntime.endpointInvalid")));
    }
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/chat/completions") {
        url.set_path(&format!("{path}/chat/completions"));
    }
    guard
        .check_url(url.as_str())
        .map_err(|_| Error::Permission(t("cli.memosOpenaiRuntime.endpointBlocked")))?;
    let mut parsed = reqwest::header::HeaderMap::new();
    if let Some(headers) = headers {
        for (name, value) in headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| config(&t("cli.memosOpenaiRuntime.headerNameInvalid")))?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err(config(&t("cli.memosOpenaiRuntime.transportHeaderOverride")));
            }
            parsed.insert(
                name,
                reqwest::header::HeaderValue::from_str(
                    value
                        .as_str()
                        .ok_or_else(|| config(&t("cli.memosOpenaiRuntime.headerValueNotString")))?,
                )
                .map_err(|_| config(&t("cli.memosOpenaiRuntime.headerValueInvalid")))?,
            );
        }
    }
    Ok(Endpoint {
        url,
        key: key.into(),
        headers: parsed,
        model: model.into(),
    })
}
impl OpenAiLlm {
    pub fn model_name(&self) -> &str {
        &self.config.common.model_name_or_path
    }
    pub fn new(
        mut config: LlmConfigFactory,
        guard: NetworkGuard,
        timeout: Duration,
    ) -> Result<Self, Error> {
        if config.backend == "qwen" {
            let headers = config
                .common
                .default_headers
                .get_or_insert_with(Default::default);
            if !headers
                .keys()
                .any(|name| name.eq_ignore_ascii_case("x-dashscope-wait-timeout"))
            {
                headers.insert(
                    "X-DashScope-Wait-Timeout".into(),
                    Value::String("30".into()),
                );
            }
        }
        if timeout.is_zero() {
            return Err(Error::Configuration(t(
                "cli.memosOpenaiRuntime.timeoutNotPositive",
            )));
        }
        if let ProviderConfig::AzureResponses(provider) = &config.provider {
            if provider.api_version.trim().is_empty() {
                return Err(Error::Configuration(t(
                    "cli.memosOpenaiRuntime.azureResponsesVersionMissing",
                )));
            }
            let mut normalized = config.clone();
            normalized.provider =
                ProviderConfig::Responses(poem_config::memos_llm::ResponsesConfig {
                    api_key: provider.api_key.clone(),
                    api_base: provider.base_url.clone(),
                    extra_body: provider.extra_body.clone(),
                    enable_thinking: provider.enable_thinking.unwrap_or(false),
                });
            let mut client = Self::new(normalized, guard, timeout)?;
            let mut url = reqwest::Url::parse(&provider.base_url).map_err(|_| {
                Error::Configuration(t("cli.memosOpenaiRuntime.azureResponsesEndpointInvalid"))
            })?;
            // AzureOpenAI responses uses the resource-level route, not chat's deployment route.
            let path = url.path().trim_end_matches('/');
            let path = if path.ends_with("/openai/responses") {
                path.to_owned()
            } else if path.ends_with("/openai") {
                format!("{path}/responses")
            } else {
                format!("{path}/openai/responses")
            };
            url.set_path(&path);
            url.query_pairs_mut()
                .append_pair("api-version", &provider.api_version);
            client.guard.check_url(url.as_str()).map_err(|_| {
                Error::Permission(t("cli.memosOpenaiRuntime.azureResponsesEndpointBlocked"))
            })?;
            client.primary.url = url;
            client.azure = true;
            return Ok(client);
        }
        if let ProviderConfig::Responses(provider) = &config.provider {
            let provider = provider.clone();
            let mut normalized = config.clone();
            normalized.provider = ProviderConfig::OpenAi(poem_config::memos_llm::OpenAiConfig {
                api_key: provider.api_key.clone(),
                api_base: provider.api_base.clone(),
                rate_limit: serde_json::json!({"enabled":false}),
                extra_body: provider.extra_body.clone(),
                enable_thinking: None,
                backup_client: false,
                backup_api_key: None,
                backup_api_base: None,
                backup_model_name_or_path: None,
                backup_headers: None,
            });
            let mut client = Self::new(normalized, guard, timeout)?;
            let mut url = reqwest::Url::parse(&provider.api_base).map_err(|_| {
                Error::Configuration(t("cli.memosOpenaiRuntime.responsesEndpointInvalid"))
            })?;
            let path = url.path().trim_end_matches('/');
            if !path.ends_with("/responses") {
                url.set_path(&format!("{path}/responses"));
            }
            client.guard.check_url(url.as_str()).map_err(|_| {
                Error::Permission(t("cli.memosOpenaiRuntime.responsesEndpointBlocked"))
            })?;
            client.primary.url = url;
            client.responses = Some(provider);
            return Ok(client);
        }
        if let ProviderConfig::Vllm(provider) = &config.provider {
            let mut normalized = config.clone();
            normalized.provider = ProviderConfig::OpenAi(poem_config::memos_llm::OpenAiConfig {
                api_key: if provider.api_key.is_empty() {
                    "dummy".into()
                } else {
                    provider.api_key.clone()
                },
                api_base: provider.api_base.clone(),
                rate_limit: serde_json::json!({"enabled":false}),
                extra_body: provider.extra_body.clone(),
                enable_thinking: None,
                backup_client: false,
                backup_api_key: None,
                backup_api_base: None,
                backup_model_name_or_path: None,
                backup_headers: None,
            });
            let mut client = Self::new(normalized, guard, timeout)?;
            client.vllm = true;
            return Ok(client);
        }
        if let ProviderConfig::Azure(provider) = &config.provider {
            let provider = provider.clone();
            let mut normalized = config.clone();
            normalized.provider = ProviderConfig::OpenAi(poem_config::memos_llm::OpenAiConfig {
                api_key: provider.api_key.clone(),
                api_base: provider.base_url.clone(),
                rate_limit: serde_json::json!({"enabled":false}),
                extra_body: provider.extra_body.clone(),
                enable_thinking: provider.enable_thinking,
                backup_client: false,
                backup_api_key: None,
                backup_api_base: None,
                backup_model_name_or_path: None,
                backup_headers: None,
            });
            let mut client = Self::new(normalized, guard, timeout)?;
            if provider.api_version.trim().is_empty() {
                return Err(Error::Configuration(t(
                    "cli.memosOpenaiRuntime.azureVersionMissing",
                )));
            }
            let mut url = reqwest::Url::parse(&provider.base_url).map_err(|_| {
                Error::Configuration(t("cli.memosOpenaiRuntime.azureEndpointInvalid"))
            })?;
            {
                let mut segments = url.path_segments_mut().map_err(|_| {
                    Error::Configuration(t("cli.memosOpenaiRuntime.azureEndpointInvalid"))
                })?;
                segments
                    .pop_if_empty()
                    .push("openai")
                    .push("deployments")
                    .push(&config.common.model_name_or_path)
                    .push("chat")
                    .push("completions");
            }
            url.query_pairs_mut()
                .append_pair("api-version", &provider.api_version);
            client
                .guard
                .check_url(url.as_str())
                .map_err(|_| Error::Permission(t("cli.memosOpenaiRuntime.azureEndpointBlocked")))?;
            client.primary.url = url;
            client.azure = true;
            return Ok(client);
        }
        let ProviderConfig::OpenAi(provider) = &config.provider else {
            return Err(Error::Configuration(t(
                "cli.memosOpenaiRuntime.requiresChatConfig",
            )));
        };
        let limit = poem_config::memos_rate_limit::LlmRateLimitConfig::parse(&provider.rate_limit)
            .map_err(Error::Configuration)?;
        crate::memos_rate_runtime::bind(&limit, &config.common.model_name_or_path, guard.clone())
            .map_err(Error::Configuration)?;
        let primary = endpoint(
            &provider.api_base,
            &provider.api_key,
            &config.common.model_name_or_path,
            config.common.default_headers.as_ref(),
            &guard,
        )?;
        let backup = if provider.backup_client {
            let model = provider
                .backup_model_name_or_path
                .as_deref()
                .unwrap_or(&config.common.model_name_or_path);
            crate::memos_rate_runtime::bind(&limit, model, guard.clone())
                .map_err(Error::Configuration)?;
            Some(endpoint(
                provider.backup_api_base.as_deref().ok_or_else(|| {
                    Error::Configuration(t("cli.memosOpenaiRuntime.backupBaseMissing"))
                })?,
                provider.backup_api_key.as_deref().ok_or_else(|| {
                    Error::Configuration(t("cli.memosOpenaiRuntime.backupKeyMissing"))
                })?,
                model,
                provider.backup_headers.as_ref(),
                &guard,
            )?)
        } else {
            None
        };
        Ok(Self {
            azure: false,
            vllm: false,
            responses: None,
            config,
            primary,
            backup,
            guard,
            timeout,
        })
    }
    /// Share activation-memory prefill transport; hitting its two-token limit is normal.
    pub fn build_vllm_kv_cache(&self, input: &Value) -> Result<String, Error> {
        if !self.vllm {
            return Err(Error::Configuration(t(
                "cli.memosOpenaiRuntime.kvPrefillRequiresVllm",
            )));
        }
        let ProviderConfig::OpenAi(provider) = &self.config.provider else {
            unreachable!()
        };
        let mut client = poem_api::memos_vllm::VllmPrefillClient::new(
            &provider.api_base,
            provider.api_key.clone(),
            self.config.common.model_name_or_path.clone(),
            self.guard.clone(),
        )
        .map_err(Error::Configuration)?
        .with_timeout(self.timeout)
        .map_err(Error::Configuration)?;
        if let Some(headers) = &self.config.common.default_headers {
            client = client.with_headers(headers).map_err(Error::Configuration)?;
        }
        client.prefill_input(input).map_err(Error::Request)
    }
    fn authentication(&self, key: &str) -> Result<reqwest::header::HeaderMap, Error> {
        let mut headers = reqwest::header::HeaderMap::new();
        let value = if self.azure {
            key.to_owned()
        } else {
            format!("Bearer {key}")
        };
        headers.insert(
            if self.azure {
                "api-key"
            } else {
                "authorization"
            },
            reqwest::header::HeaderValue::from_str(&value)
                .map_err(|_| Error::Configuration(t("cli.memosOpenaiRuntime.authHeaderInvalid")))?,
        );
        Ok(headers)
    }
    fn send_managed(
        &self,
        client: &reqwest::blocking::Client,
        endpoint: &Endpoint,
        body: &Value,
    ) -> Result<reqwest::blocking::Response, Error> {
        let ProviderConfig::OpenAi(provider) = &self.config.provider else {
            unreachable!()
        };
        let config = poem_config::memos_rate_limit::LlmRateLimitConfig::parse(&provider.rate_limit)
            .map_err(Error::Configuration)?;
        let model = body["model"]
            .as_str()
            .ok_or_else(|| Error::Configuration(t("cli.memosOpenaiRuntime.requestModelMissing")))?;
        let limiter = crate::memos_rate_runtime::bind(&config, model, self.guard.clone())
            .map_err(Error::Configuration)?;
        let mut remaining = limiter
            .as_ref()
            .map(|limiter| Duration::from_secs_f64(limiter.rule.max_wait_seconds));
        let attempts = limiter
            .as_ref()
            .map(|limiter| limiter.rule.retry_attempts as u32)
            .unwrap_or(0);
        for attempt in 0..=attempts {
            self.guard
                .check_url(endpoint.url.as_str())
                .map_err(|_| Error::Permission(t("cli.memosOpenaiRuntime.modelRequestBlocked")))?;
            if let Some(limiter) = &limiter {
                let started = std::time::Instant::now();
                limiter.acquire(remaining).map_err(|_| Error::RateLimit)?;
                remaining = remaining.map(|remaining| remaining.saturating_sub(started.elapsed()));
            }
            let result = client
                .post(endpoint.url.clone())
                .headers(self.authentication(&endpoint.key)?)
                .headers(endpoint.headers.clone())
                .json(body)
                .send();
            if attempt == attempts {
                return result
                    .map_err(|_| Error::Request(t("cli.memosOpenaiRuntime.modelRequestFailed")));
            }
            let limiter = limiter.as_ref().unwrap();
            let (status, connection_error, headers) = match &result {
                Ok(response) => {
                    let headers = response
                        .headers()
                        .iter()
                        .filter_map(|(name, value)| {
                            value
                                .to_str()
                                .ok()
                                .map(|value| (name.to_string(), value.to_owned()))
                        })
                        .collect();
                    (Some(response.status().as_u16()), false, headers)
                }
                Err(_) => (None, true, Default::default()),
            };
            let delay = poem_memory::memos_retry::delay(
                &limiter.rule,
                attempt,
                status,
                connection_error,
                &headers,
                chrono::Utc::now(),
                rand::random(),
            )
            .map_err(Error::Configuration)?;
            if let Some(delay) = delay {
                drop(result);
                std::thread::sleep(delay);
            } else {
                return result
                    .map_err(|_| Error::Request(t("cli.memosOpenaiRuntime.modelRequestFailed")));
            }
        }
        unreachable!()
    }
    fn call(&self, endpoint: &Endpoint, body: &Value) -> Result<Completion, Error> {
        self.guard
            .check_url(endpoint.url.as_str())
            .map_err(|_| Error::Permission(t("cli.memosOpenaiRuntime.requestBlocked")))?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(endpoint.url.as_str()) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| Error::Configuration(t("cli.memosOpenaiRuntime.proxyInvalid")))?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| Error::Configuration(t("cli.memosOpenaiRuntime.httpInitFailed")))?;
        let response = self.send_managed(&client, endpoint, body)?;
        if response.status().as_u16() == 429 {
            return Err(Error::RateLimit);
        }
        if !response.status().is_success() {
            return Err(Error::Request(t_with_params(
                "cli.memosOpenaiRuntime.httpStatus",
                &[("status", response.status().as_u16().to_string().as_str())],
            )));
        }
        let mut value: Value = response
            .json()
            .map_err(|_| Error::Request(t("cli.memosOpenaiRuntime.responseJsonInvalid")))?;
        if self.responses.is_some() {
            return poem_memory::memos_responses::parse_response(
                &value,
                self.config.common.remove_think_prefix,
            )
            .map_err(Error::Request);
        }
        if value["choices"][0]["finish_reason"] == "length" {
            return Err(Error::Request(t(
                "cli.memosOpenaiRuntime.responseTruncated",
            )));
        }
        if self.vllm {
            if let Some(message) = value["choices"][0]["message"].as_object_mut() {
                let reasoning = message.remove("reasoning");
                message.remove("reasoning_content");
                if let Some(reasoning) = reasoning {
                    message.insert("reasoning_content".into(), reasoning);
                }
            }
        }
        if self.azure {
            if let Some(message) = value["choices"][0]["message"].as_object_mut() {
                message.remove("reasoning_content");
            }
        }
        parse_response(&value, self.config.common.remove_think_prefix).map_err(Error::Request)
    }
    /// Stream without replaying a partial response through a backup model.
    pub fn generate_stream(
        &self,
        messages: &Value,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), Error> {
        self.generate_stream_scoped(None, messages, overrides, emit)
    }

    pub fn generate_stream_for_operation(
        &self,
        operation: &str,
        messages: &Value,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), Error> {
        self.generate_stream_scoped(Some(operation), messages, overrides, emit)
    }

    fn generate_stream_scoped(
        &self,
        operation: Option<&str>,
        messages: &Value,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), Error> {
        let ProviderConfig::OpenAi(provider) = &self.config.provider else {
            unreachable!()
        };
        let mut body = request_body(&self.config.common, provider, messages, overrides)
            .map_err(Error::Configuration)?;
        if let Some(provider) = &self.responses {
            body = poem_memory::memos_responses::request_body(
                &self.config.common,
                provider,
                messages,
                overrides,
            )
            .map_err(Error::Configuration)?;
        }
        if body.get("tools").is_some_and(|tools| {
            !tools.is_null() && tools.as_array().is_none_or(|tools| !tools.is_empty())
        }) {
            return Err(Error::Configuration(t(
                "cli.memosOpenaiRuntime.streamingToolsUnsupported",
            )));
        }
        if self.azure {
            body["model"] = Value::String(self.config.common.model_name_or_path.clone());
        }
        if self.vllm {
            body["model"] = Value::String(self.config.common.model_name_or_path.clone());
        }
        body["stream"] = Value::Bool(true);
        self.bind_operation(&mut body, operation)?;
        if operation.is_some() {
            crate::memos_llm_factory::reserve_generation_budget(&body, overrides)
                .map_err(Error::Configuration)?;
        }
        self.guard
            .check_url(self.primary.url.as_str())
            .map_err(|_| Error::Permission(t("cli.memosOpenaiRuntime.requestBlocked")))?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(self.primary.url.as_str()) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| Error::Configuration(t("cli.memosOpenaiRuntime.proxyInvalid")))?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| Error::Configuration(t("cli.memosOpenaiRuntime.httpInitFailed")))?;
        let mut response = self.send_managed(&client, &self.primary, &body)?;
        if response.status().as_u16() == 429 {
            return Err(Error::RateLimit);
        }
        if !response.status().is_success() {
            return Err(Error::Request(t_with_params(
                "cli.memosOpenaiRuntime.streamHttpStatus",
                &[("status", response.status().as_u16().to_string().as_str())],
            )));
        }
        use std::io::Read;
        let mut decoder = poem_memory::memos_openai_stream::SseDecoder::default();
        let mut state = poem_memory::memos_openai_stream::ChatStream::new(
            self.config.common.remove_think_prefix,
        );
        let mut responses_state =
            poem_memory::memos_responses::StreamState::new(self.config.common.remove_think_prefix);
        let mut buffer = [0; 8192];
        loop {
            let count = response
                .read(&mut buffer)
                .map_err(|_| Error::Request(t("cli.memosOpenaiRuntime.streamReadFailed")))?;
            if count == 0 {
                decoder.end().map_err(Error::Request)?;
                return Err(Error::Request(t("cli.memosOpenaiRuntime.streamEndedEarly")));
            }
            for mut event in decoder.feed(&buffer[..count]).map_err(Error::Request)? {
                if self.responses.is_some() {
                    for piece in responses_state.push(&event).map_err(Error::Request)? {
                        if !emit(&piece) {
                            return Err(Error::Request(t(
                                "cli.memosOpenaiRuntime.responsesStreamCanceled",
                            )));
                        }
                    }
                    if responses_state.done() {
                        return Ok(());
                    }
                    continue;
                }
                if self.vllm && event != "[DONE]" {
                    if let Ok(mut chunk) = serde_json::from_str::<Value>(&event) {
                        if let Some(delta) = chunk["choices"][0]["delta"].as_object_mut() {
                            let reasoning = delta.remove("reasoning");
                            delta.remove("reasoning_content");
                            if let Some(reasoning) = reasoning {
                                delta.insert("reasoning_content".into(), reasoning);
                            }
                        }
                        event = chunk.to_string();
                    }
                }
                for piece in state.push(&event).map_err(Error::Request)? {
                    if !emit(&piece) {
                        return Err(Error::Request(t("cli.memosOpenaiRuntime.streamCanceled")));
                    }
                }
                if state.done() {
                    return Ok(());
                }
            }
        }
    }

    pub fn generate(&self, messages: &Value, overrides: &Overrides) -> Result<Completion, Error> {
        self.generate_scoped(None, messages, overrides)
    }

    pub fn generate_for_operation(
        &self,
        operation: &str,
        messages: &Value,
        overrides: &Overrides,
    ) -> Result<Completion, Error> {
        self.generate_scoped(Some(operation), messages, overrides)
    }

    fn bind_operation(&self, body: &mut Value, operation: Option<&str>) -> Result<(), Error> {
        let model = body["model"]
            .as_str()
            .ok_or_else(|| Error::Configuration(t("cli.memosOpenaiRuntime.memoryRequestNoModel")))?
            .to_string();
        if let Some(tools) = body.get_mut("tools") {
            crate::memos_llm_factory::adapt_memory_tool_descriptions(&model, tools);
        }
        let Some(operation) = operation else {
            return Ok(());
        };
        let model = body["model"].as_str().ok_or_else(|| {
            Error::Configuration(t("cli.memosOpenaiRuntime.operationRequestNoModel"))
        })?;
        let field = if self.responses.is_some() {
            "input"
        } else {
            "messages"
        };
        let bound = crate::memos_llm_factory::operation_messages(model, operation, &body[field])
            .map_err(Error::Configuration)?;
        body[field] = if self.responses.is_some() {
            poem_memory::memos_responses::convert_input(&bound).map_err(Error::Configuration)?
        } else {
            bound
        };
        Ok(())
    }

    fn generate_scoped(
        &self,
        operation: Option<&str>,
        messages: &Value,
        overrides: &Overrides,
    ) -> Result<Completion, Error> {
        let ProviderConfig::OpenAi(provider) = &self.config.provider else {
            unreachable!()
        };
        let mut body = request_body(&self.config.common, provider, messages, overrides)
            .map_err(Error::Configuration)?;
        if self.azure {
            body["model"] = Value::String(self.config.common.model_name_or_path.clone());
        }
        if self.vllm
            && body["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
        {
            body.as_object_mut()
                .unwrap()
                .entry("tool_choice")
                .or_insert(Value::String("auto".into()));
        }
        if let Some(provider) = &self.responses {
            body = poem_memory::memos_responses::request_body(
                &self.config.common,
                provider,
                messages,
                overrides,
            )
            .map_err(Error::Configuration)?;
        }
        if self.azure {
            body["model"] = Value::String(self.config.common.model_name_or_path.clone());
        }
        // Keep the original body for fallback; never carry one model's injected
        // operation guidance into a request to a different endpoint/model.
        let mut primary_body = body.clone();
        self.bind_operation(&mut primary_body, operation)?;
        match self.call(&self.primary, &primary_body) {
            Ok(result) => Ok(result),
            Err(Error::Request(error)) => {
                let Some(backup) = &self.backup else {
                    return Err(Error::Request(error));
                };
                body["model"] = Value::String(backup.model.clone());
                self.bind_operation(&mut body, operation)?;
                self.call(backup, &body)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn prompt_operation_is_rebound_to_the_actual_backup_model_without_stale_guidance() {
        let (primary, first) = server(503, json!({}));
        let (backup, second) = server(200, json!({"choices":[{"message":{"content":"done"}}]}));
        let mut value = config(&primary);
        value["config"]["model_name_or_path"] = json!("gpt-6.1-sol");
        value["config"]["backup_client"] = json!(true);
        value["config"]["backup_api_base"] = json!(backup);
        value["config"]["backup_api_key"] = json!("backup-key");
        value["config"]["backup_model_name_or_path"] = json!("claude-sonnet-4-5");
        let client = OpenAiLlm::new(
            LlmConfigFactory::parse(&value, &Default::default()).unwrap(),
            guard(),
            Duration::from_secs(3),
        )
        .unwrap();
        let input = json!([{"role":"system","content":"Preserve caller JSON schema"},{"role":"user","content":"actual task evidence"}]);
        let original = input.clone();
        let options = Overrides {
            tools: Some(
                json!([{"type":"function","function":{"name":"Read","description":"Native read","strict":false,"parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}}}]),
            ),
            ..Default::default()
        };
        let original_options = options.tools.clone();
        client
            .generate_for_operation("init", &input, &options)
            .unwrap();
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert!(first.contains("gpt/codex-rs/tui/prompt_for_init_command.md"));
        assert!(!first.contains("claude/system-prompts/agent-prompt-claude-md-creation.md"));
        assert!(second.contains("claude/system-prompts/agent-prompt-claude-md-creation.md"));
        assert!(!second.contains("gpt/codex-rs/tui/prompt_for_init_command.md"));
        for wire in [&first, &second] {
            assert!(wire.contains("Preserve caller JSON schema"));
            assert!(wire.contains("actual task evidence"));
        }
        assert_eq!(input, original);
        assert_eq!(options.tools, original_options);
        for (wire, family) in [(&first, "gpt"), (&second, "claude")] {
            let body: Value = serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            let function = &body["tools"][0]["function"];
            assert!(
                function["description"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("[PoemAI tool guidance: {family}]"))
            );
            assert_eq!(function["strict"], false);
            assert_eq!(function["parameters"]["required"], json!(["file_path"]));
        }
    }

    #[test]
    fn prompt_operation_uses_wire_model_after_override_and_native_response_conversion() {
        for backend in ["openai", "openai_new"] {
            let response = if backend == "openai" {
                json!({"choices":[{"message":{"content":"done"}}]})
            } else {
                json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}]})
            };
            let (base, server) = server(200, response);
            let mut value = json!({"backend":backend,"config":{"model_name_or_path":"gpt-6.1-sol","api_base":base,"api_key":"fixture"}});
            if backend == "openai" {
                value["config"]["rate_limit"] = json!({"enabled":false});
            }
            let client = OpenAiLlm::new(
                LlmConfigFactory::parse(&value, &Default::default()).unwrap(),
                guard(),
                Duration::from_secs(3),
            )
            .unwrap();
            client.generate_for_operation("init", &json!([{"role":"user","content":"actual task"}]), &Overrides {model:Some("deepseek-v3".into()), tools:Some(json!([{"type":"function","function":{"name":"Read","description":"Native read","strict":false,"parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}}}])), ..Default::default()}).unwrap();
            let wire = server.join().unwrap();
            assert!(wire.contains("generic/packages/opencode/src/command/template/initialize.txt"));
            assert!(!wire.contains("gpt/codex-rs/tui/prompt_for_init_command.md"));
            let body: Value = serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], "deepseek-v3");
            let function = if backend == "openai" {
                &body["tools"][0]["function"]
            } else {
                &body["tools"][0]
            };
            assert!(
                function["description"]
                    .as_str()
                    .unwrap()
                    .contains("[PoemAI tool guidance: generic]")
            );
            assert_eq!(function["parameters"]["required"], json!(["file_path"]));
            assert_eq!(function["strict"], false);
            assert!(
                body[if backend == "openai" {
                    "messages"
                } else {
                    "input"
                }]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
            );
        }
    }
    pub(crate) fn select_api(context: &mut crate::CliContext, endpoint: &str, model: &str) {
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(endpoint.into());
        context.runtime_config.project.api.api_key = Some("shared-fixture-key".into());
        context.runtime_config.project.api.model = Some(model.into());
        context.runtime_config.project.api.timeout_ms = Some(3000);
        context.runtime_config.project.api.retry_count = Some(0);
    }
    pub(crate) fn server(
        status: u16,
        response: Value,
    ) -> (String, std::thread::JoinHandle<String>) {
        server_sequence(vec![(status, response)])
    }
    pub(crate) fn server_sequence(
        responses: Vec<(u16, Value)>,
    ) -> (String, std::thread::JoinHandle<String>) {
        server_responses(responses, None)
    }
    /// One selected API serves generation and embeddings, as in the application.
    /// Capture every request so integration tests can assert both operations.
    pub(crate) fn shared_server(
        responses: Vec<(u16, Value)>,
        embeddings: Vec<(u16, Value)>,
    ) -> (String, std::thread::JoinHandle<String>) {
        server_responses(responses, Some(embeddings))
    }
    fn server_responses(
        responses: Vec<(u16, Value)>,
        embeddings: Option<Vec<(u16, Value)>>,
    ) -> (String, std::thread::JoinHandle<String>) {
        let capture_all = embeddings.is_some();
        let mut responses = std::collections::VecDeque::from(responses);
        let mut embeddings = std::collections::VecDeque::from(embeddings.unwrap_or_default());
        serve_requests(
            responses.len() + embeddings.len(),
            capture_all,
            move |request| {
                let queue =
                    if capture_all && request.lines().next().unwrap().contains("/embeddings") {
                        &mut embeddings
                    } else {
                        &mut responses
                    };
                queue.pop_front().expect("unexpected fixture request route")
            },
        )
    }
    /// Parallel branches share one API; route by request content, not arrival order.
    pub(crate) fn routed_server(
        count: usize,
        response: impl FnMut(&str) -> (u16, Value) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<String>) {
        serve_requests(count, true, response)
    }
    fn serve_requests(
        count: usize,
        capture_all: bool,
        mut response: impl FnMut(&str) -> (u16, Value) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut last = String::new();
            for _ in 0..count {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let (mut socket, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "model fixture received no expected request"
                            );
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("model fixture accept failed: {error}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|s| s.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8(bytes).unwrap();
                let (status, value) = response(&request);
                let body = value.to_string();
                write!(socket,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                if capture_all {
                    last.push_str(&request);
                    last.push('\n');
                } else {
                    last = request;
                }
            }
            last
        });
        (base, handle)
    }
    fn config(base: &str) -> Value {
        json!({"backend":"openai","config":{"model_name_or_path":"primary","api_base":base,"api_key":"primary-key","max_tokens":123,"temperature":0.25,"top_p":0.8,"rate_limit":{"enabled":false},"default_headers":{"x-native":"yes"},"extra_body":{"vendor":"native"},"enable_thinking":false}})
    }
    fn guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
    }
    #[test]
    fn real_http_primary_failure_uses_configured_backup_and_preserves_body() {
        let (primary, first) = server(503, json!({}));
        let (backup, second) = server(
            200,
            json!({"choices":[{"message":{"content":"answer","reasoning_content":"reason"},"finish_reason":"stop"}]}),
        );
        let mut value = config(&primary);
        value["config"]["backup_client"] = json!(true);
        value["config"]["backup_api_base"] = json!(backup);
        value["config"]["backup_api_key"] = json!("backup-key");
        value["config"]["backup_model_name_or_path"] = json!("backup-model");
        let config = LlmConfigFactory::parse(&value, &Default::default()).unwrap();
        let client = OpenAiLlm::new(config, guard(), Duration::from_secs(3)).unwrap();
        assert_eq!(
            client
                .generate(
                    &json!([{"role":"user","content":"hello"}]),
                    &Overrides::default()
                )
                .unwrap(),
            Completion::Text("<think>reason</think>answer".into())
        );
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert!(first.starts_with("POST /v1/chat/completions"));
        assert!(
            second
                .to_lowercase()
                .contains("authorization: bearer backup-key")
        );
        for (request, model) in [(first, "primary"), (second, "backup-model")] {
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], model);
            assert_eq!(body["max_tokens"], 123);
            assert_eq!(body["vendor"], "native");
            assert_eq!(body["enable_thinking"], false);
        }
    }
    #[test]
    fn rate_limit_response_and_network_denial_do_not_fall_back() {
        let (base, server) = server(429, json!({}));
        let config = LlmConfigFactory::parse(&config(&base), &Default::default()).unwrap();
        let client = OpenAiLlm::new(config.clone(), guard(), Duration::from_secs(3)).unwrap();
        assert_eq!(
            client
                .generate(
                    &json!([{"role":"user","content":"hello"}]),
                    &Overrides::default()
                )
                .unwrap_err(),
            Error::RateLimit
        );
        server.join().unwrap();
        assert!(matches!(
            OpenAiLlm::new(
                config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll),
                Duration::from_secs(3)
            ),
            Err(Error::Permission(_))
        ));
    }
}
#[cfg(test)]
pub(crate) mod stream_http_tests {
    use super::*;
    use serde_json::json;
    pub(crate) fn server(payload: String) -> (String, std::thread::JoinHandle<String>) {
        server_sequence(vec![payload])
    }
    pub(crate) fn server_sequence(
        payloads: Vec<String>,
    ) -> (String, std::thread::JoinHandle<String>) {
        server_status_sequence(payloads.into_iter().map(|payload| (200, payload)).collect())
    }
    pub(crate) fn server_status_sequence(
        payloads: Vec<(u16, String)>,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut captured = Vec::new();
            for (status, payload) in payloads {
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        Err(error) => panic!("fixture did not receive a model request: {error}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                socket.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",payload.len()).as_bytes()).unwrap();
                for part in payload.as_bytes().chunks(3) {
                    if socket.write_all(part).is_err() {
                        break;
                    }
                }
                captured.push(String::from_utf8(bytes).unwrap());
            }
            captured.join("\n")
        });
        (base, handle)
    }
    #[test]
    fn actual_sse_http_success_cancel_and_premature_eof() {
        for (cancel, complete, model) in [
            (false, true, "gpt-6.1-sol"),
            (true, true, "claude-sonnet-4-5"),
            (false, false, "deepseek-v3"),
        ] {
            let mut payload = format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"choices":[{"delta":{"reasoning_content":"中文😀"},"finish_reason":null}]}),
                json!({"choices":[{"delta":{"content":"回答"},"finish_reason":"stop"}]})
            );
            if complete {
                payload.push_str("data: [DONE]\n\n");
            }
            let (base, handle) = server(payload);
            let config=LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":"stream-model","api_key":"key","api_base":base,"rate_limit":{"enabled":false}}}),&Default::default()).unwrap();
            let client = OpenAiLlm::new(
                config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            let mut output = String::new();
            let client = crate::memos_llm_factory::ModelLlm::OpenAi(client);
            let result = client.generate_stream_for_operation(
                "memory_answer",
                &json!([{"role":"user","content":"hello"}]),
                &Overrides {
                    model: Some(model.into()),
                    ..Default::default()
                },
                &mut |piece| {
                    output.push_str(piece);
                    !cancel
                },
            );
            if cancel {
                assert!(result.unwrap_err().to_string().contains("canceled"));
            } else if !complete {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("before completion")
                );
            } else {
                result.unwrap();
                assert_eq!(output, "<think>中文😀</think>回答");
            }
            let request = handle.join().unwrap();
            assert!(request.starts_with("POST /v1/chat/completions "));
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["stream"], true);
            assert_eq!(body["model"], model);
            let system = body["messages"][0]["content"].as_str().unwrap();
            assert!(system.starts_with(poem_agent::builtin_prompts::for_model(model).role.trim()));
            assert!(system.contains("Host memory_answer output contract"));
            assert_eq!(body["messages"][1]["content"], "hello");
        }
    }
}
#[cfg(test)]
mod azure_tests {
    use super::*;
    use serde_json::json;
    fn client(base: &str) -> OpenAiLlm {
        let config=LlmConfigFactory::parse(&json!({"backend":"azure","config":{"model_name_or_path":"deployment","api_key":"azure-secret","base_url":base,"api_version":"2024-03-01-preview","extra_body":{"vendor_flag":true},"enable_thinking":true}}),&Default::default()).unwrap();
        OpenAiLlm::new(
            config,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
        )
        .unwrap()
    }
    fn request_contract(request: &str, stream: bool) {
        assert!(request.starts_with("POST /v1/openai/deployments/deployment/chat/completions?api-version=2024-03-01-preview "));
        let header = request.split("\r\n\r\n").next().unwrap().to_lowercase();
        assert!(header.contains("api-key: azure-secret"));
        assert!(!header.contains("authorization:"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "deployment");
        assert_eq!(body["vendor_flag"], true);
        assert_eq!(body["enable_thinking"], true);
        if stream {
            assert_eq!(body["stream"], true);
        }
    }
    #[test]
    fn actual_azure_chat_auth_path_and_response_semantics() {
        let (base, handle) = super::tests::server(
            200,
            json!({"choices":[{"message":{"content":"回答","reasoning_content":"ignored per upstream Azure nonstream"},"finish_reason":"stop"}]}),
        );
        assert_eq!(
            client(&base)
                .generate(
                    &json!([{"role":"user","content":"hi"}]),
                    &Overrides {
                        model: Some("ignored-model".into()),
                        ..Default::default()
                    }
                )
                .unwrap(),
            Completion::Text("回答".into())
        );
        request_contract(&handle.join().unwrap(), false);
    }
    #[test]
    fn actual_azure_stream_uses_deployment_and_api_key() {
        let payload = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"reasoning_content":"思考"}}]}),
            json!({"choices":[{"delta":{"content":"回答"},"finish_reason":"stop"}]})
        );
        let (base, handle) = super::stream_http_tests::server(payload);
        let mut output = String::new();
        client(&base)
            .generate_stream(
                &json!([{"role":"user","content":"hi"}]),
                &Default::default(),
                &mut |piece| {
                    output.push_str(piece);
                    true
                },
            )
            .unwrap();
        assert_eq!(output, "<think>思考</think>回答");
        request_contract(&handle.join().unwrap(), true);
    }
}
#[cfg(test)]
mod vllm_tests {
    use super::*;
    use serde_json::json;
    fn client(base: &str) -> OpenAiLlm {
        let config = LlmConfigFactory::parse(
            &json!({"backend":"vllm","config":{"model_name_or_path":"local","api_base":base}}),
            &Default::default(),
        )
        .unwrap();
        OpenAiLlm::new(
            config,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
        )
        .unwrap()
    }
    #[test]
    fn actual_chat_and_prefill_contracts() {
        let (base, handle) = super::tests::server(
            200,
            json!({"choices":[{"message":{"content":"answer","reasoning":"reason"}}]}),
        );
        assert_eq!(
            client(&base)
                .generate(
                    &json!([{"role":"user","content":"hi"}]),
                    &Default::default()
                )
                .unwrap(),
            Completion::Text("<think>reason</think>answer".into())
        );
        assert!(handle.join().unwrap().contains("Bearer dummy"));
        let (base, handle) = super::tests::server(
            200,
            json!({"choices":[{"message":{"content":"ok"},"finish_reason":"length"}]}),
        );
        let client = client(&base);
        assert!(client.build_vllm_kv_cache(&json!([])).is_err());
        assert!(client.build_vllm_kv_cache(&json!(["one", 7])).is_err());
        assert_eq!(
            client
                .build_vllm_kv_cache(&json!(["tea", "music"]))
                .unwrap(),
            "System: Below is some information about the user.\ntea music"
        );
        let request = handle.join().unwrap();
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["max_tokens"], 2);
        assert_eq!(body["temperature"], 0.0);
        assert_eq!(body["top_p"], 1.0);
    }
    #[test]
    fn actual_stream_converts_vllm_reasoning() {
        let payload = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"reasoning":"reason","content":"answer"},"finish_reason":"stop"}]})
        );
        let (base, handle) = super::stream_http_tests::server(payload);
        let mut output = String::new();
        client(&base)
            .generate_stream(
                &json!([{"role":"user","content":"hi"}]),
                &Overrides {
                    model: Some("ignored".into()),
                    ..Default::default()
                },
                &mut |piece| {
                    output.push_str(piece);
                    true
                },
            )
            .unwrap();
        assert_eq!(output, "<think>reason</think>answer");
        let request = handle.join().unwrap();
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "local");
    }
}
#[cfg(test)]
mod responses_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_responses_http_text_and_tool_result() {
        for backend in ["openai_new", "azure_new"] {
            for output in [
                json!([{"type":"message","content":[{"type":"output_text","text":"回答"}]}]),
                json!([{"type":"function_call","call_id":"c1","name":"read","arguments":"{\"path\":\"file\"}"}]),
            ] {
                let (base, handle) =
                    super::tests::server(200, json!({"status":"completed","output":output}));
                let mut value = json!({"backend":backend,"config":{"model_name_or_path":"responses-model","api_key":"key","enable_thinking":true}});
                value["config"][if backend == "azure_new" {
                    "base_url"
                } else {
                    "api_base"
                }] = json!(base);
                let config = LlmConfigFactory::parse(&value, &Default::default()).unwrap();
                let client = OpenAiLlm::new(
                    config,
                    NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                        .with_loopback_for_tests(),
                    Duration::from_secs(3),
                )
                .unwrap();
                let result = client
                    .generate(
                        &json!([{"role":"user","content":"hi"}]),
                        &Overrides {
                            model: (backend == "azure_new").then(|| "ignored-override".into()),
                            max_tokens: Some(55),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                if output[0]["type"] == "message" {
                    assert_eq!(result, Completion::Text("回答".into()));
                } else {
                    assert_eq!(
                        result,
                        Completion::ToolCalls(vec![
                            json!({"tool_call_id":"c1","function_name":"read","arguments":{"path":"file"}})
                        ])
                    );
                }
                let request = handle.join().unwrap();
                assert!(request.starts_with(if backend == "azure_new" {
                    "POST /v1/openai/responses?api-version=2024-03-01-preview "
                } else {
                    "POST /v1/responses "
                }));
                assert!(request.to_lowercase().contains(if backend == "azure_new" {
                    "api-key: key"
                } else {
                    "authorization: bearer key"
                }));
                let body: Value =
                    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body["max_output_tokens"], 55);
                assert_eq!(body["model"], "responses-model");
                assert_eq!(body["reasoning"]["effort"], "low");
                assert!(body.get("messages").is_none());
                assert_eq!(body["input"][0]["content"], "hi");
            }
        }
    }
}
#[cfg(test)]
mod responses_stream_http_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_responses_sse_success_cancel_failure_and_eof() {
        for backend in ["openai_new", "azure_new"] {
            for (remove, ending, cancel) in [
                (false, "completed", false),
                (true, "completed", false),
                (false, "completed", true),
                (false, "incomplete", false),
                (false, "failed", false),
                (false, "error", false),
                (false, "eof", false),
            ] {
                let mut payload = String::new();
                for event in [
                    json!({"type":"response.created"}),
                    json!({"type":"response.reasoning_summary_text.delta","delta":"思考😀"}),
                    json!({"type":"response.output_text.delta","delta":"回答"}),
                ] {
                    payload += &format!(
                        "event: {}\ndata: {event}\n\n",
                        event["type"].as_str().unwrap()
                    );
                }
                if ending != "eof" {
                    let event = if ending == "completed" {
                        json!({"type":"response.completed","response":{"status":"completed"}})
                    } else if ending == "failed" {
                        json!({"type":"response.failed","response":{"status":"failed","error":{"message":"fixture error"}}})
                    } else if ending == "error" {
                        json!({"type":"error","message":"fixture error"})
                    } else {
                        json!({"type":"response.incomplete","response":{"status":"incomplete"}})
                    };
                    payload += &format!("data: {event}\n\n");
                }
                let (base, handle) = super::stream_http_tests::server(payload);
                let mut value = json!({"backend":backend,"config":{"model_name_or_path":"responses-model","api_key":"key","enable_thinking":true,"remove_think_prefix":remove}});
                value["config"][if backend == "azure_new" {
                    "base_url"
                } else {
                    "api_base"
                }] = json!(base);
                let config = LlmConfigFactory::parse(&value, &Default::default()).unwrap();
                let client = OpenAiLlm::new(
                    config,
                    NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                        .with_loopback_for_tests(),
                    Duration::from_secs(3),
                )
                .unwrap();
                let mut output = String::new();
                let result = client.generate_stream_for_operation(
                    "memory_answer",
                    &json!([{"role":"user","content":"hi"}]),
                    &Overrides {
                        model: (backend == "azure_new").then(|| "ignored-override".into()),
                        ..Default::default()
                    },
                    &mut |piece| {
                        output += piece;
                        !cancel
                    },
                );
                if cancel {
                    assert!(result.unwrap_err().to_string().contains("canceled"));
                } else if ending == "incomplete" {
                    assert!(result.unwrap_err().to_string().contains("incomplete"));
                } else if ending == "failed" || ending == "error" {
                    assert!(result.is_err());
                } else if ending == "eof" {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("before completion")
                    );
                } else {
                    result.unwrap();
                    assert_eq!(
                        output,
                        if remove {
                            "回答"
                        } else {
                            "<think>思考😀</think>回答"
                        }
                    );
                }
                let request = handle.join().unwrap();
                assert!(request.starts_with(if backend == "azure_new" {
                    "POST /v1/openai/responses?api-version=2024-03-01-preview "
                } else {
                    "POST /v1/responses "
                }));
                assert!(request.to_lowercase().contains(if backend == "azure_new" {
                    "api-key: key"
                } else {
                    "authorization: bearer key"
                }));
                let body: Value =
                    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body["stream"], true);
                assert_eq!(body["model"], "responses-model");
                assert_eq!(body["max_output_tokens"], 8192);
                assert!(body.get("messages").is_none());
                assert_eq!(body["input"][0]["role"], "system");
                let system = body["input"][0]["content"].as_str().unwrap();
                assert!(
                    system.starts_with(
                        poem_agent::builtin_prompts::for_model("responses-model")
                            .role
                            .trim()
                    )
                );
                assert!(system.contains("Host memory_answer output contract"));
                assert_eq!(body["input"][1]["content"], "hi");
            }
        }
    }
}
#[cfg(test)]
mod azure_responses_tests {
    use super::*;
    use serde_json::json;
    fn config(base: &str) -> LlmConfigFactory {
        LlmConfigFactory::parse(&json!({"backend":"azure_new","config":{"model_name_or_path":"deployment","api_key":"fixture-key","base_url":base,"api_version":"2025-03-01-preview","extra_body":{"vendor":true},"enable_thinking":true}}), &Default::default()).unwrap()
    }
    #[test]
    fn configuration_policy_and_streaming_tools_fail_before_transport() {
        let deny = NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll);
        assert!(matches!(
            OpenAiLlm::new(config("https://example.com"), deny, Duration::from_secs(3)),
            Err(Error::Permission(_))
        ));
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let client = OpenAiLlm::new(
            config("http://127.0.0.1:9/openai"),
            guard.clone(),
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(client.primary.url.path(), "/openai/responses");
        let result = client.generate_stream(&json!([{"role":"user","content":"hi"}]), &Overrides {tools:Some(json!([{"type":"function","function":{"name":"read","parameters":{"type":"object"}}}])), ..Default::default()}, &mut |_| panic!("unexpected emission"));
        assert!(matches!(result, Err(Error::Configuration(_))));
        let mut invalid = config("http://127.0.0.1:9");
        let ProviderConfig::AzureResponses(provider) = &mut invalid.provider else {
            unreachable!()
        };
        provider.api_version.clear();
        assert!(matches!(
            OpenAiLlm::new(invalid, guard, Duration::from_secs(3)),
            Err(Error::Configuration(_))
        ));
    }
    #[test]
    fn actual_factory_http_errors_are_not_chat_or_success() {
        for status in [401, 429, 500] {
            let (base, handle) =
                super::tests::server(status, json!({"error":{"message":"fixture failure"}}));
            let client = crate::memos_llm_factory::ModelLlm::new(
                config(&base),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            assert!(
                client
                    .generate(
                        &json!([{"role":"user","content":"hi"}]),
                        &Default::default()
                    )
                    .is_err()
            );
            let request = handle.join().unwrap();
            assert!(
                request.starts_with("POST /v1/openai/responses?api-version=2025-03-01-preview ")
            );
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["vendor"], true);
            assert_eq!(body["reasoning"]["effort"], "low");
            assert!(body.get("messages").is_none());
        }
    }
}
#[cfg(test)]
mod responses_vision_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_image_reader_uses_responses_parts() {
        let (base, handle) = super::tests::server(
            200,
            json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"{\"summary\":\"actual description\"}"}]}]}),
        );
        let config=LlmConfigFactory::parse(&json!({"backend":"openai_new","config":{"model_name_or_path":"vision","api_key":"key","api_base":base}}),&Default::default()).unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        super::tests::select_api(&mut context, &base, "vision");
        context.runtime_config.project.api.format = "responses".into();
        context.runtime_config.project.sandbox = None;
        let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let result = crate::memos_reader_runtime::analyze_image(
            &context,
            &config,
            &json!({"image_url":{"url":data,"detail":"high"}}),
            &["context".into()],
            None,
        )
        .unwrap();
        assert_eq!(result["memory list"][0]["value"], "actual description");
        let request = handle.join().unwrap();
        assert!(request.starts_with("POST /v1/responses "));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let parts = body["input"][0]["content"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "input_text");
        let image = parts
            .iter()
            .find(|part| part["type"] == "input_image")
            .unwrap();
        assert_eq!(image["image_url"], data);
        assert_eq!(image["detail"], "high");
    }
}
#[cfg(test)]
mod responses_tool_http_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_tool_definition_and_result_history_use_responses_contract() {
        for backend in ["openai_new", "azure_new"] {
            let (base, handle) = super::tests::server(
                200,
                json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}),
            );
            let mut value =
                json!({"backend":backend,"config":{"model_name_or_path":"model","api_key":"key"}});
            value["config"][if backend == "azure_new" {
                "base_url"
            } else {
                "api_base"
            }] = json!(base);
            let config = LlmConfigFactory::parse(&value, &Default::default()).unwrap();
            let client = OpenAiLlm::new(
                config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            let messages = json!([{"role":"user","content":"read"},{"role":"assistant","content":null,"tool_calls":[{"id":"call-1","function":{"name":"read","arguments":"{\"path\":\"file\"}"}}]},{"role":"tool","tool_call_id":"call-1","content":"file contents"}]);
            let overrides = Overrides {
                tools: Some(
                    json!([{"type":"function","function":{"name":"read","description":"read file","parameters":{"type":"object"},"strict":false}}]),
                ),
                ..Default::default()
            };
            assert_eq!(
                client.generate(&messages, &overrides).unwrap(),
                Completion::Text("done".into())
            );
            let request = handle.join().unwrap();
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert!(body["tools"][0].get("function").is_none());
            assert_eq!(body["tools"][0]["name"], "read");
            assert_eq!(body["input"][1]["type"], "function_call");
            assert_eq!(body["input"][1]["call_id"], "call-1");
            assert_eq!(
                body["input"][2],
                json!({"type":"function_call_output","call_id":"call-1","output":"file contents"})
            );
        }
    }
}
#[cfg(test)]
mod compatible_backend_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn qwen_default_timeout_and_explicit_case_insensitive_override_are_sent() {
        for configured in [None, Some("45")] {
            let (base, handle) =
                super::tests::server(200, json!({"choices":[{"message":{"content":"answer"}}]}));
            let mut value = json!({"backend":"qwen","config":{"model_name_or_path":"qwen-model","api_key":"key","api_base":base,"rate_limit":{"enabled":false}}});
            if let Some(timeout) = configured {
                value["config"]["default_headers"] = json!({"x-Dashscope-Wait-Timeout":timeout});
            }
            let config = LlmConfigFactory::parse(&value, &Default::default()).unwrap();
            let original = config.to_value();
            let client = OpenAiLlm::new(
                config.clone(),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            assert_eq!(config.to_value(), original);
            client
                .generate(
                    &json!([{"role":"user","content":"hi"}]),
                    &Default::default(),
                )
                .unwrap();
            let request = handle.join().unwrap().to_lowercase();
            let headers = request.split("\r\n\r\n").next().unwrap();
            assert_eq!(headers.matches("x-dashscope-wait-timeout:").count(), 1);
            assert!(headers.contains(&format!(
                "x-dashscope-wait-timeout: {}",
                configured.unwrap_or("30")
            )));
        }
    }
    #[test]
    fn deepseek_and_minimax_use_shared_runtime_without_qwen_headers() {
        for backend in ["deepseek", "minimax"] {
            let (base, handle) = super::tests::server(
                200,
                json!({"choices":[{"message":{"content":"answer","reasoning_content":"reason"}}]}),
            );
            let config=LlmConfigFactory::parse(&json!({"backend":backend,"config":{"model_name_or_path":"model","api_key":"key","api_base":base,"rate_limit":{"enabled":false}}}),&Default::default()).unwrap();
            let client = OpenAiLlm::new(
                config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            assert_eq!(
                client
                    .generate(
                        &json!([{"role":"user","content":"hi"}]),
                        &Default::default()
                    )
                    .unwrap(),
                Completion::Text("<think>reason</think>answer".into())
            );
            assert!(
                !handle
                    .join()
                    .unwrap()
                    .to_lowercase()
                    .contains("x-dashscope-wait-timeout")
            );
        }
    }
}
#[cfg(test)]
mod managed_rate_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn each_http_retry_acquires_a_new_redis_permit() {
        use std::io::{BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let redis = std::thread::spawn(move || {
            let mut commands = Vec::new();
            for _ in 0..2 {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                commands.push(poem_api::memos_redis_resp::read_reply(&mut reader).unwrap());
                reader.get_mut().write_all(b"*2\r\n:1\r\n:0\r\n").unwrap();
            }
            commands
        });
        let (base, http) = super::tests::server_sequence(vec![
            (503, json!({"error":"unavailable"})),
            (200, json!({"choices":[{"message":{"content":"success"}}]})),
        ]);
        let model = format!("limited-{}", uuid::Uuid::new_v4());
        let config=LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":model,"api_key":"key","api_base":base,"rate_limit":{"enabled":true,"redis_host":"127.0.0.1","redis_port":port,"retry_attempts":1,"retry_initial_delay":0.001,"retry_max_delay":0.001,"rules":{model.clone():{}}}}}),&Default::default()).unwrap();
        let client = OpenAiLlm::new(
            config,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(
            client
                .generate(
                    &json!([{"role":"user","content":"hi"}]),
                    &Default::default()
                )
                .unwrap(),
            Completion::Text("success".into())
        );
        let commands = redis.join().unwrap();
        assert_eq!(commands.len(), 2);
        for command in commands {
            let poem_api::memos_redis_resp::Reply::Array(Some(parts)) = command else {
                panic!()
            };
            assert_eq!(
                parts[0],
                poem_api::memos_redis_resp::Reply::Bulk(Some(b"EVAL".to_vec()))
            );
            assert_eq!(
                parts[3],
                poem_api::memos_redis_resp::Reply::Bulk(Some(
                    format!("memos:llm:gcra:{model}").into_bytes()
                ))
            );
        }
        assert!(
            http.join()
                .unwrap()
                .starts_with("POST /v1/chat/completions ")
        );
    }
}
#[cfg(test)]
mod managed_failure_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn redis_failure_respects_open_closed_and_never_falls_back() {
        use std::io::{BufReader, Write};
        for fail_open in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let redis = std::thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                poem_api::memos_redis_resp::read_reply(&mut reader).unwrap();
                reader
                    .get_mut()
                    .write_all(b"-ERR invalid state\r\n")
                    .unwrap();
            });
            let (base, http) = if fail_open {
                let (base, handle) = super::tests::server(
                    200,
                    json!({"choices":[{"message":{"content":"allowed"}}]}),
                );
                (base, Some(handle))
            } else {
                ("http://127.0.0.1:1/v1".into(), None)
            };
            let model = format!("failure-{}", uuid::Uuid::new_v4());
            let config=LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":model,"api_key":"key","api_base":base,"backup_client":true,"backup_api_base":"http://127.0.0.1:2/v1","backup_api_key":"backup","backup_model_name_or_path":"unselected-backup","rate_limit":{"enabled":true,"redis_host":"127.0.0.1","redis_port":port,"failure_mode":if fail_open{"open"}else{"closed"},"rules":{model.clone():{}}}}}),&Default::default()).unwrap();
            let client = OpenAiLlm::new(
                config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(3),
            )
            .unwrap();
            let result = client.generate(
                &json!([{"role":"user","content":"hi"}]),
                &Default::default(),
            );
            if fail_open {
                assert_eq!(result.unwrap(), Completion::Text("allowed".into()));
                http.unwrap().join().unwrap();
            } else {
                assert_eq!(result.unwrap_err(), Error::RateLimit);
            }
            redis.join().unwrap();
        }
    }
}
