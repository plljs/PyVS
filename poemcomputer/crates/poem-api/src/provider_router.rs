use crate::{ApiError, ModelEventCallback, ModelProvider, ModelRequest, ModelStreamResponse};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct RouteProvider {
    provider_name: String,
    provider: Box<dyn ModelProvider>,
    health: Mutex<RouteHealth>,
}

#[derive(Default)]
struct RouteHealth {
    consecutive_failures: u32,
    unavailable_until: Option<Instant>,
}

/// 将模型请求分派到特定提供商的运行时，连续发生暂时性故障后回退到主提供商。
pub struct MultiplexModelProvider<P> {
    primary: P,
    primary_provider_name: String,
    primary_model: String,
    routes: HashMap<(String, String), RouteProvider>,
    failure_threshold: u32,
    cooldown: Duration,
}

impl<P: ModelProvider> MultiplexModelProvider<P> {
    pub fn new(
        primary: P,
        primary_provider_name: impl Into<String>,
        primary_model: impl Into<String>,
    ) -> Result<Self, String> {
        let primary_provider_name = primary_provider_name.into();
        let primary_model = primary_model.into();
        if primary_provider_name.trim().is_empty() || primary_model.trim().is_empty() {
            return Err("multiplex primary provider and model cannot be empty".to_string());
        }
        Ok(Self {
            primary,
            primary_provider_name,
            primary_model,
            routes: HashMap::new(),
            failure_threshold: 3,
            cooldown: Duration::from_secs(30),
        })
    }

    pub fn register(
        &mut self,
        provider_name: impl Into<String>,
        model: impl Into<String>,
        provider: Box<dyn ModelProvider>,
    ) -> Result<(), String> {
        let provider_name = provider_name.into();
        let model = model.into();
        if provider_name.trim().is_empty() || model.trim().is_empty() {
            return Err("multiplex route provider and model cannot be empty".to_string());
        }
        let route_key = (provider_name.clone(), model.clone());
        if self.routes.contains_key(&route_key) {
            return Err(format!(
                "duplicate multiplex model route: {provider_name}/{model}"
            ));
        }
        self.routes.insert(
            route_key,
            RouteProvider {
                provider_name,
                provider,
                health: Mutex::new(RouteHealth::default()),
            },
        );
        Ok(())
    }

    pub fn with_health_policy(mut self, failure_threshold: u32, cooldown: Duration) -> Self {
        self.failure_threshold = failure_threshold.max(1);
        self.cooldown = cooldown.max(Duration::from_millis(1));
        self
    }

    fn fallback_request(&self, mut request: ModelRequest) -> ModelRequest {
        request.model.clone_from(&self.primary_model);
        request.provider_hint = Some(self.primary_provider_name.clone());
        request
    }

    fn route_for(&self, request: &ModelRequest) -> Option<&RouteProvider> {
        if let Some(provider) = request.provider_hint.as_ref() {
            return self.routes.get(&(provider.clone(), request.model.clone()));
        }

        let mut matches = self
            .routes
            .iter()
            .filter(|((_, model), _)| model == &request.model)
            .map(|(_, route)| route);
        let route = matches.next()?;
        if matches.next().is_some() {
            // 同一模型有多条路由且请求未指定 provider_hint：无法确定唯一路由，
            // 明确回落到主提供商（行为不变，但必须可观测）。候选按 provider 名排序，日志稳定。
            let mut candidates = self.ambiguous_route_providers(&request.model);
            candidates.sort();
            tracing::warn!(
                model = %request.model,
                candidate_providers = ?candidates,
                selected_provider = %self.primary_provider_name,
                selected_model = %self.primary_model,
                "ambiguous model route without provider hint; using primary provider; set provider_hint to choose a route explicitly"
            );
            return None;
        }
        Some(route)
    }

    /// 返回注册在 `model` 下的所有路由的 provider 名（用于歧义诊断与测试）。
    fn ambiguous_route_providers(&self, model: &str) -> Vec<String> {
        self.routes
            .iter()
            .filter(|((_, route_model), _)| route_model == model)
            .map(|(_, route)| route.provider_name.clone())
            .collect()
    }

    fn route_is_available(route: &RouteProvider) -> bool {
        let mut health = route
            .health
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if health
            .unavailable_until
            .is_some_and(|deadline| Instant::now() < deadline)
        {
            return false;
        }
        health.unavailable_until = None;
        true
    }

    fn record_success(route: &RouteProvider) {
        let mut health = route
            .health
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        health.consecutive_failures = 0;
        health.unavailable_until = None;
    }

    fn record_failure(&self, route: &RouteProvider) {
        let mut health = route
            .health
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        health.consecutive_failures = health.consecutive_failures.saturating_add(1);
        if health.consecutive_failures >= self.failure_threshold {
            health.unavailable_until = Some(Instant::now() + self.cooldown);
        }
    }

    fn dispatch(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let Some(route) = self.route_for(&request) else {
            return self.primary.stream_message(request);
        };
        if !Self::route_is_available(route) {
            poem_telemetry::runtime_metrics()
                .record_model_provider_route(&route.provider_name, "fallback");
            tracing::warn!(
                provider = %route.provider_name,
                model = %request.model,
                fallback_provider = %self.primary_provider_name,
                fallback_model = %self.primary_model,
                "model route circuit is open; using primary provider"
            );
            let fallback = self.fallback_request(request);
            return self.primary.stream_message(fallback);
        }

        let fallback = request.clone();
        let result = route.provider.stream_message(request);
        match result {
            Ok(response) => {
                Self::record_success(route);
                poem_telemetry::runtime_metrics()
                    .record_model_provider_route(&route.provider_name, "success");
                Ok(response)
            }
            Err(error) if error.is_retryable() => {
                self.record_failure(route);
                poem_telemetry::runtime_metrics()
                    .record_model_provider_route(&route.provider_name, "fallback");
                tracing::warn!(
                    provider = %route.provider_name,
                    model = %fallback.model,
                    fallback_provider = %self.primary_provider_name,
                    fallback_model = %self.primary_model,
                    error = %error,
                    "model route failed; using primary provider"
                );
                self.primary.stream_message(self.fallback_request(fallback))
            }
            Err(error) => Err(error),
        }
    }

    fn dispatch_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let Some(route) = self.route_for(&request) else {
            return self.primary.stream_message_with_callback(request, callback);
        };
        if !Self::route_is_available(route) {
            poem_telemetry::runtime_metrics()
                .record_model_provider_route(&route.provider_name, "fallback");
            let fallback = self.fallback_request(request);
            return self
                .primary
                .stream_message_with_callback(fallback, callback);
        }

        let fallback = request.clone();
        let mut observed_event = false;
        let result = {
            let mut tracking_callback: ModelEventCallback<'_> = Box::new(|event| {
                if !matches!(event, crate::ModelStreamEvent::Query(
                    poem_protocol::QueryEvent::Transition { reason, .. }
                ) if reason.starts_with("api_retry:"))
                {
                    observed_event = true;
                }
                callback(event);
            });
            route
                .provider
                .stream_message_with_callback(request, &mut tracking_callback)
        };
        match result {
            Ok(response) => {
                Self::record_success(route);
                poem_telemetry::runtime_metrics()
                    .record_model_provider_route(&route.provider_name, "success");
                Ok(response)
            }
            Err(error) if error.is_retryable() => {
                self.record_failure(route);
                tracing::warn!(
                    provider = %route.provider_name,
                    model = %fallback.model,
                    fallback_provider = %self.primary_provider_name,
                    fallback_model = %self.primary_model,
                    observed_event,
                    error = %error,
                    "streaming model route failed"
                );
                if observed_event {
                    poem_telemetry::runtime_metrics()
                        .record_model_provider_route(&route.provider_name, "partial_failure");
                    Err(error)
                } else {
                    poem_telemetry::runtime_metrics()
                        .record_model_provider_route(&route.provider_name, "fallback");
                    self.primary
                        .stream_message_with_callback(self.fallback_request(fallback), callback)
                }
            }
            Err(error) => Err(error),
        }
    }
}

impl<P: ModelProvider> ModelProvider for MultiplexModelProvider<P> {
    fn name(&self) -> &'static str {
        "multiplex"
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        self.dispatch(request)
    }

    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        self.dispatch_with_callback(request, callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModelStreamEvent, Usage};
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
    use std::sync::Arc;

    #[derive(Clone)]
    struct RecordingProvider {
        name: &'static str,
        models: Arc<Mutex<Vec<String>>>,
        error: Option<ApiError>,
    }

    impl RecordingProvider {
        fn successful(name: &'static str) -> Self {
            Self {
                name,
                models: Arc::new(Mutex::new(Vec::new())),
                error: None,
            }
        }

        fn failing(name: &'static str, error: ApiError) -> Self {
            Self {
                name,
                models: Arc::new(Mutex::new(Vec::new())),
                error: Some(error),
            }
        }
    }

    impl ModelProvider for RecordingProvider {
        fn name(&self) -> &'static str {
            self.name
        }

        fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            self.models
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.model);
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(ModelStreamResponse {
                events: vec![QueryEvent::Message {
                    message: Message::text(MessageRole::Assistant, self.name),
                }],
                usage: Usage::default(),
                stop_reason: Some("end_turn".to_string()),
            })
        }
    }

    struct PartialStreamingProvider;

    impl ModelProvider for PartialStreamingProvider {
        fn name(&self) -> &'static str {
            "partial"
        }

        fn stream_message(&self, _request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            Err(ApiError::ProviderUnavailable {
                reason: "stream interrupted".to_string(),
            })
        }

        fn stream_message_with_callback(
            &self,
            _request: ModelRequest,
            callback: &mut ModelEventCallback<'_>,
        ) -> Result<ModelStreamResponse, ApiError> {
            callback(&ModelStreamEvent::Query(QueryEvent::AssistantDelta {
                text: "partial".to_string(),
            }));
            Err(ApiError::ProviderUnavailable {
                reason: "stream interrupted".to_string(),
            })
        }
    }

    fn request(model: &str) -> ModelRequest {
        ModelRequest::new(
            SessionId::new("provider-router-test").unwrap(),
            model,
            vec![Message::text(MessageRole::User, "test")],
        )
        .unwrap()
    }

    #[test]
    fn dispatches_registered_model_to_alternate_provider() {
        let primary = RecordingProvider::successful("cloud");
        let alternate = RecordingProvider::successful("local");
        let alternate_models = alternate.models.clone();
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("ollama", "local-model", Box::new(alternate))
            .unwrap();

        let response = provider.stream_message(request("local-model")).unwrap();

        assert_eq!(alternate_models.lock().unwrap().as_slice(), ["local-model"]);
        assert!(matches!(
            &response.events[0],
            QueryEvent::Message { message } if message.text_content() == "local"
        ));
    }

    #[test]
    fn retryable_alternate_failure_falls_back_to_primary_model() {
        let primary = RecordingProvider::successful("cloud");
        let primary_models = primary.models.clone();
        let alternate = RecordingProvider::failing(
            "local",
            ApiError::ProviderUnavailable {
                reason: "offline".to_string(),
            },
        );
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("ollama", "local-model", Box::new(alternate))
            .unwrap();

        provider.stream_message(request("local-model")).unwrap();

        assert_eq!(primary_models.lock().unwrap().as_slice(), ["cloud-model"]);
    }

    #[test]
    fn invalid_alternate_request_is_not_hidden_by_fallback() {
        let primary = RecordingProvider::successful("cloud");
        let primary_models = primary.models.clone();
        let alternate = RecordingProvider::failing(
            "local",
            ApiError::InvalidRequest {
                reason: "bad schema".to_string(),
            },
        );
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("ollama", "local-model", Box::new(alternate))
            .unwrap();

        let error = provider.stream_message(request("local-model")).unwrap_err();

        assert!(matches!(error, ApiError::InvalidRequest { .. }));
        assert!(primary_models.lock().unwrap().is_empty());
    }

    #[test]
    fn callback_failure_before_first_event_falls_back_to_primary() {
        let primary = RecordingProvider::successful("cloud");
        let primary_models = primary.models.clone();
        let alternate = RecordingProvider::failing(
            "local",
            ApiError::ProviderUnavailable {
                reason: "offline".to_string(),
            },
        );
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("ollama", "local-model", Box::new(alternate))
            .unwrap();
        let mut events = Vec::new();
        let mut callback: ModelEventCallback<'_> =
            Box::new(|event| events.push(format!("{event:?}")));

        provider
            .stream_message_with_callback(request("local-model"), &mut callback)
            .unwrap();
        drop(callback);

        assert_eq!(primary_models.lock().unwrap().as_slice(), ["cloud-model"]);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn retry_notice_does_not_block_provider_fallback() {
        struct RetryingProvider;
        impl ModelProvider for RetryingProvider {
            fn name(&self) -> &'static str {
                "retrying"
            }
            fn stream_message(&self, _: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
                Err(ApiError::ProviderUnavailable {
                    reason: "HTTP 503".into(),
                })
            }
            fn stream_message_with_callback(
                &self,
                request: ModelRequest,
                callback: &mut ModelEventCallback<'_>,
            ) -> Result<ModelStreamResponse, ApiError> {
                callback(&ModelStreamEvent::Query(QueryEvent::Transition {
                    reason: "api_retry: provider=local retry=1/1 wait_ms=10 error=HTTP 503".into(),
                    attempt: Some(1),
                }));
                self.stream_message(request)
            }
        }
        let primary = RecordingProvider::successful("cloud");
        let models = primary.models.clone();
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("local", "local-model", Box::new(RetryingProvider))
            .unwrap();
        let mut events = Vec::new();
        let mut callback: ModelEventCallback<'_> = Box::new(|event| events.push(event.clone()));
        provider
            .stream_message_with_callback(request("local-model"), &mut callback)
            .unwrap();
        drop(callback);
        assert_eq!(models.lock().unwrap().as_slice(), ["cloud-model"]);
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn callback_failure_after_partial_event_does_not_duplicate_stream() {
        let primary = RecordingProvider::successful("cloud");
        let primary_models = primary.models.clone();
        let mut provider =
            MultiplexModelProvider::new(primary, "anthropic", "cloud-model").unwrap();
        provider
            .register("ollama", "local-model", Box::new(PartialStreamingProvider))
            .unwrap();
        let mut events = Vec::new();
        let mut callback: ModelEventCallback<'_> = Box::new(|event| {
            if let ModelStreamEvent::Query(QueryEvent::AssistantDelta { text }) = event {
                events.push(text.clone());
            }
        });

        let error = provider
            .stream_message_with_callback(request("local-model"), &mut callback)
            .unwrap_err();
        drop(callback);

        assert!(matches!(error, ApiError::ProviderUnavailable { .. }));
        assert_eq!(events, ["partial"]);
        assert!(primary_models.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod ambiguous_route_tests {
    use super::*;
    use crate::{ModelStreamEvent, Usage};
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};

    struct NamedProvider(&'static str);

    impl ModelProvider for NamedProvider {
        fn name(&self) -> &'static str {
            self.0
        }

        fn stream_message(&self, _request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            Ok(ModelStreamResponse {
                events: vec![QueryEvent::Message {
                    message: Message::text(MessageRole::Assistant, self.0),
                }],
                usage: Usage::default(),
                stop_reason: Some("end_turn".to_string()),
            })
        }
    }

    fn request(model: &str, hint: Option<&str>) -> ModelRequest {
        let mut request = ModelRequest::new(
            SessionId::new("ambiguous-route-test").unwrap(),
            model,
            vec![Message::text(MessageRole::User, "test")],
        )
        .unwrap();
        request.provider_hint = hint.map(str::to_string);
        request
    }

    fn router_with_two_routes_for_shared_model() -> MultiplexModelProvider<NamedProvider> {
        let mut provider =
            MultiplexModelProvider::new(NamedProvider("cloud"), "anthropic", "cloud-model")
                .unwrap();
        // 注册顺序故意与字典序相反，验证选择不依赖 HashMap 迭代顺序。
        provider
            .register("zeta", "shared-model", Box::new(NamedProvider("zeta")))
            .unwrap();
        provider
            .register("alpha", "shared-model", Box::new(NamedProvider("alpha")))
            .unwrap();
        provider
    }

    #[test]
    fn ambiguous_route_without_hint_falls_back_to_primary_deterministically() {
        let provider = router_with_two_routes_for_shared_model();
        for _ in 0..32 {
            let response = provider
                .stream_message(request("shared-model", None))
                .unwrap();
            assert!(matches!(
                &response.events[0],
                QueryEvent::Message { message } if message.text_content() == "cloud"
            ));
        }
    }

    #[test]
    fn ambiguous_route_candidates_are_reported_in_stable_order() {
        let provider = router_with_two_routes_for_shared_model();
        let mut candidates = provider.ambiguous_route_providers("shared-model");
        candidates.sort();
        assert_eq!(candidates, vec!["alpha".to_string(), "zeta".to_string()]);
        // 同输入多次结果相同
        for _ in 0..16 {
            assert!(provider.route_for(&request("shared-model", None)).is_none());
        }
    }

    #[test]
    fn ambiguous_route_is_resolved_by_explicit_hint() {
        let provider = router_with_two_routes_for_shared_model();
        let response = provider
            .stream_message(request("shared-model", Some("zeta")))
            .unwrap();
        assert!(matches!(
            &response.events[0],
            QueryEvent::Message { message } if message.text_content() == "zeta"
        ));
    }
}
