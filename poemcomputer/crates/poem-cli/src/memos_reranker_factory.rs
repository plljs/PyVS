//! Executable local and HTTP BGE reranker dispatch.
use poem_config::memos_reranker_config::RerankerConfigFactory;
use poem_i18n::t;
use poem_memory::{memos::TextualMemoryItem, memos_reranker::LocalReranker};
use serde_json::Value;

pub enum Reranker {
    Local(LocalReranker),
    Http(poem_api::memos_reranker::HttpBgeReranker),
}
impl Reranker {
    pub fn from_config(
        context: &crate::CliContext,
        config: &RerankerConfigFactory,
    ) -> Result<Self, String> {
        let backend = config.backend.to_lowercase();
        if !matches!(
            backend.as_str(),
            "http_bge" | "bge" | "http_bge_strategy" | "bge_strategy"
        ) {
            return LocalReranker::from_config(config).map(Self::Local);
        }
        let options = &config.config;
        let endpoint = options
            .get("reranker_url")
            .and_then(Value::as_str)
            .ok_or_else(|| t("cli.memosRerankerFactory.missingUrl"))?;
        let mut client = poem_api::memos_reranker::HttpBgeReranker::new(
            endpoint,
            crate::runtime::model_api_network_guard(context),
        )?;
        if matches!(backend.as_str(), "http_bge_strategy" | "bge_strategy") {
            client.strategy = Some(poem_api::memos_reranker_strategy::Strategy::parse(
                options
                    .get("reranker_strategy")
                    .map(|v| {
                        v.as_str()
                            .ok_or_else(|| t("cli.memosRerankerFactory.invalidStrategy"))
                    })
                    .transpose()?
                    .unwrap_or("single_turn"),
            )?);
        }
        client.rerank_source = options
            .get("rerank_source")
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| t("cli.memosRerankerFactory.invalidRerankSource"))
            })
            .transpose()?
            .filter(|s| !s.is_empty());
        client.max_query_tokens = options
            .get("max_query_tokens")
            .filter(|v| !v.is_null())
            .map(|v| {
                serde_json::from_value(v.clone())
                    .map_err(|_| t("cli.memosRerankerFactory.invalidMaxQueryTokens"))
            })
            .transpose()?;
        client.concate_len = options
            .get("concate_len")
            .filter(|v| !v.is_null())
            .map(|v| {
                serde_json::from_value(v.clone())
                    .map_err(|_| t("cli.memosRerankerFactory.invalidConcateLen"))
            })
            .transpose()?;
        if let Some(model) = options.get("model") {
            client.model = model
                .as_str()
                .ok_or_else(|| t("cli.memosRerankerFactory.invalidModel"))?
                .into();
        }
        if let Some(timeout) = options.get("timeout") {
            let seconds = timeout
                .as_f64()
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or_else(|| t("cli.memosRerankerFactory.invalidTimeout"))?;
            client.timeout = std::time::Duration::try_from_secs_f64(seconds)
                .map_err(|_| t("cli.memosRerankerFactory.invalidTimeout"))?;
        }
        if let Some(headers) = options.get("headers_extra").filter(|v| !v.is_null()) {
            for (key, value) in headers
                .as_object()
                .ok_or_else(|| t("cli.memosRerankerFactory.invalidHeaders"))?
            {
                let key = key
                    .parse::<reqwest::header::HeaderName>()
                    .map_err(|_| t("cli.memosRerankerFactory.invalidHeaderName"))?;
                let value = value
                    .as_str()
                    .ok_or_else(|| t("cli.memosRerankerFactory.invalidHeaderValue"))?
                    .parse::<reqwest::header::HeaderValue>()
                    .map_err(|_| t("cli.memosRerankerFactory.invalidHeaderValue"))?;
                client.headers.insert(key, value);
            }
        }
        if let Some(weights) = options.get("boost_weights").filter(|v| !v.is_null()) {
            client.boost_weights = serde_json::from_value(weights.clone())
                .map_err(|_| t("cli.memosRerankerFactory.invalidBoostWeights"))?;
        }
        if let Some(default) = options.get("boost_default") {
            client.boost_default = default
                .as_f64()
                .ok_or_else(|| t("cli.memosRerankerFactory.invalidBoostDefault"))?;
        }
        if !client.boost_default.is_finite()
            || client.boost_weights.values().any(|v| !v.is_finite())
        {
            return Err(t("cli.memosRerankerFactory.nonfiniteBoost"));
        }
        Ok(Self::Http(client))
    }

    pub fn rerank(
        &self,
        query: &str,
        items: &[TextualMemoryItem],
        query_vector: Option<&[f64]>,
        top_k: usize,
        priority: Option<&Value>,
    ) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
        match self {
            Self::Local(local) => local.rerank(items, query_vector, top_k),
            Self::Http(client) => {
                let values = items
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| t("cli.memosRerankerFactory.cannotSerializeItems"))?;
                client
                    .rerank(query, &values, top_k, priority)
                    .into_iter()
                    .map(|(value, score)| {
                        serde_json::from_value(value)
                            .map(|item| (item, score))
                            .map_err(|_| t("cli.memosRerankerFactory.cannotDeserializeItem"))
                    })
                    .collect()
            }
        }
    }
}
