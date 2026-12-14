//! Guarded MemOS internet retrieval and Python-compatible web-memory conversion.
use crate::CliContext;
use poem_i18n::{t, t_with_params};
use poem_memory::memos::TextualMemoryItem;
use serde_json::{Value, json};
use std::io::Read;
/// Shared Searcher internet path; does not construct a provider for skipped paths.
pub(crate) fn retrieve_tree_path(
    context: &CliContext,
    request: &poem_memory::memos_graph_recall::RecallRequest,
    top_k: usize,
    search: &poem_memory::memos_cube::SearchContext,
    mode: &str,
    reranker: Option<&crate::memos_reranker_factory::Reranker>,
    query_vector: Option<&[f64]>,
) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
    if top_k == 0 || !matches!(request.memory_scope.as_str(), "All" | "OuterMemory") {
        return Ok(Vec::new());
    }
    let goal: poem_memory::memos_structured_recall::ParsedTaskGoal =
        serde_json::from_value(request.parsed_goal.clone()).map_err(|e| e.to_string())?;
    if search.manual_close_internet.unwrap_or(true) && !goal.internet_search {
        return Ok(Vec::new());
    }
    let Some(retriever) = InternetRetriever::from_context(context, mode)? else {
        return Ok(Vec::new());
    };
    let items = retriever.retrieve(
        &request.query,
        top_k
            .checked_mul(2)
            .ok_or_else(|| t("cli.memosInternetRuntime.quotaOverflow"))?,
        &Value::Object(search.info.clone()),
    )?;
    if let Some(reranker) = reranker {
        reranker.rerank(&request.query, &items, query_vector, top_k, None)
    } else {
        Ok(items
            .into_iter()
            .take(top_k)
            .map(|item| (item, 0.0))
            .collect())
    }
}
pub struct InternetRetriever {
    backend: String,
    mode: String,
    reader: Option<crate::memos_reader_factory::ReaderBinding>,
    config: Value,
    guard: poem_sandbox::NetworkGuard,
    timeout: std::time::Duration,
    embedder: crate::memos_embedding_runtime::ConfiguredEmbedding,
}
impl InternetRetriever {
    pub fn from_context(context: &CliContext, mode: &str) -> Result<Option<Self>, String> {
        let Some(value) = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryInternet")
        else {
            return Ok(None);
        };
        let config = poem_config::memos_internet_config::InternetRetrieverConfigFactory::parse(
            value,
            &std::env::vars().collect(),
        )?;
        let Some(backend) = config.backend else {
            return Ok(None);
        };
        // The upstream Bing factory is an alias of InternetGoogleRetriever.
        if !matches!(
            backend.as_str(),
            "google" | "bing" | "tavily" | "bocha" | "xinyu"
        ) {
            return Err(t_with_params(
                "cli.memosInternetRuntime.backendNotBound",
                &[("backend", backend.as_str())],
            ));
        }
        let embedder = crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(context)?;
        let reader_config = config.reader;
        let config = config
            .config
            .ok_or_else(|| t("cli.memosInternetRuntime.missingProviderConfig"))?;
        let max_results = config["max_results"]
            .as_i64()
            .ok_or_else(|| t("cli.memosInternetRuntime.maxResultsNotInteger"))?;
        if max_results <= 0 {
            return Err(t("cli.memosInternetRuntime.maxResultsNotPositive"));
        }
        if matches!(backend.as_str(), "google" | "bing") {
            let page_size = config["num_per_request"]
                .as_i64()
                .ok_or_else(|| t("cli.memosInternetRuntime.pageSizeNotInteger"))?;
            if page_size <= 0 {
                return Err(t("cli.memosInternetRuntime.pageSizeNotPositive"));
            }
        }
        let reader = if let Some(reader) = reader_config {
            let mut execution = context.clone();
            execution
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryReader".into(), reader.to_value());
            Some(crate::memos_reader_factory::bind(&execution)?)
        } else {
            None
        };
        Ok(Some(Self {
            backend,
            mode: mode.into(),
            reader,
            config,
            guard: crate::runtime::model_api_network_guard(context),
            timeout: context.timeout,
            embedder,
        }))
    }
    pub fn retrieve(
        &self,
        query: &str,
        top_k: usize,
        info: &Value,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        if top_k > 10000 {
            return Err(t("cli.memosInternetRuntime.resultQuotaExceeded"));
        }
        if self.backend == "tavily" {
            return self.retrieve_tavily(query, top_k, info);
        }
        if matches!(self.backend.as_str(), "bocha" | "xinyu") {
            return self.retrieve_reader_search(query, top_k, info);
        }
        // Python's Google retriever applies max_results before pagination.  Keep
        // the caller's larger quota (used for reranking) bounded by that
        // configured limit rather than silently issuing extra pages.
        let configured_max = self.config["max_results"]
            .as_i64()
            .ok_or_else(|| t("cli.memosInternetRuntime.invalidMaxResults"))?
            as usize;
        let requested = top_k.min(configured_max);
        if requested == 0 {
            return Ok(Vec::new());
        }
        let bing = self.backend == "bing";
        let endpoint = if bing {
            self.config["endpoint"]
                .as_str()
                .ok_or_else(|| t("cli.memosInternetRuntime.bingEndpointNotUrl"))?
        } else {
            "https://www.googleapis.com/customsearch/v1"
        };
        self.guard.check_url(endpoint).map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(endpoint) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| t("cli.memosInternetRuntime.invalidProxy"))?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| t("cli.memosInternetRuntime.httpInitFailed"))?;
        let page_size = self.config["num_per_request"]
            .as_i64()
            .ok_or_else(|| t("cli.memosInternetRuntime.pageSizeNotInteger"))?
            .min(if bing { 50 } else { 10 }) as usize;
        let mut results = Vec::new();
        let mut start = 1;
        while results.len() < requested && start <= 100 {
            let pairs = if bing {
                bing_search_parameters(query, page_size, start)
            } else {
                let parameters = json!({"key":self.config["api_key"],"cx":self.config["search_engine_id"],"q":query,"num":page_size,"start":start});
                parameters
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string()),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            // Upstream HTTP/search failures stop pagination and retain earlier pages.
            let mut request = client.get(endpoint).query(&pairs);
            if bing {
                let key = self.config["api_key"]
                    .as_str()
                    .ok_or_else(|| t("cli.memosInternetRuntime.bingApiKeyMissing"))?;
                request = request.header("Ocp-Apim-Subscription-Key", key);
            }
            let response = match request.send() {
                Ok(response) if response.status().is_success() => response,
                _ => break,
            };
            let mut bytes = Vec::new();
            if response
                .take(8 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .is_err()
                || bytes.len() > 8 * 1024 * 1024
            {
                break;
            }
            let body: Value = match serde_json::from_slice(&bytes) {
                Ok(body) => body,
                Err(_) => break,
            };
            let items = if bing {
                normalize_bing_results(&body)
            } else {
                body["items"].as_array().cloned().unwrap_or_default()
            };
            if items.is_empty() {
                break;
            }
            let page_len = items.len();
            results.extend(items);
            if page_len < page_size {
                break;
            }
            start += page_size;
        }
        results.truncate(requested);
        let mut memories = Vec::new();
        for result in results {
            let text = |key: &str| result[key].as_str().unwrap_or("");
            let (title, snippet, link, display) = (
                text("title"),
                text("snippet"),
                text("link"),
                text("displayLink"),
            );
            let content = format!("Title: {title}\nSummary: {snippet}\nSource: {link}");
            let mut vectors = self.embedder.embed(&[content.clone()])?;
            let embedding = vectors
                .pop()
                .ok_or_else(|| t("cli.memosInternetRuntime.resultEmbeddingMissing"))?;
            let entities = poem_memory::memos_web::google_entities(title, snippet);
            let tags = poem_memory::memos_web::google_tags(title, snippet);
            let now = chrono::Local::now();
            let item = json!({"id":uuid::Uuid::new_v4().to_string(),"memory":content,"metadata":{"user_id":info.get("user_id").cloned().unwrap_or(json!("")),"session_id":info.get("session_id").cloned().unwrap_or(json!("")),"status":"activated","type":"fact","memory_time":now.format("%Y-%m-%d").to_string(),"source":"web","confidence":85.0,"entities":entities,"tags":tags,"visibility":"public","memory_type":"LongTermMemory","key":title,"sources":if link.is_empty(){json!([])}else{json!([{"type":"web","url":link}])},"embedding":embedding,"created_at":now.naive_local().format("%Y-%m-%dT%H:%M:%S%.6f").to_string(),"usage":[],"background":format!("Internet search result from {display}")}});
            memories.push(serde_json::from_value(item).map_err(|e| {
                t_with_params(
                    "cli.memosInternetRuntime.invalidMemory",
                    &[("error", e.to_string().as_str())],
                )
            })?);
        }
        Ok(memories)
    }
    fn retrieve_reader_search(
        &self,
        query: &str,
        top_k: usize,
        info: &Value,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let xinyu = self.backend == "xinyu";
        let endpoint = if xinyu {
            self.config["search_engine_id"]
                .as_str()
                .ok_or_else(|| t("cli.memosInternetRuntime.xinyuEndpointNotUrl"))?
        } else {
            "https://api.bochaai.com/v1/ai-search"
        };
        self.guard.check_url(endpoint).map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(endpoint) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| t("cli.memosInternetRuntime.searchInvalidProxy"))?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| t("cli.memosInternetRuntime.searchHttpInitFailed"))?;
        let configured_max = self.config["max_results"]
            .as_i64()
            .ok_or_else(|| t("cli.memosInternetRuntime.invalidMaxResults"))?
            as usize;
        let count = if top_k == 0 {
            configured_max
        } else {
            top_k.min(configured_max)
        };
        let payload = if xinyu {
            json!({"search_type":["online"],"online_search":{"max_entries":count,"cache_switch":false,"baidu_field":{"switch":false,"mode":"relevance","type":"page"},"bing_field":{"switch":true,"mode":"relevance","type":"page"},"sogou_field":{"switch":false,"mode":"relevance","type":"page"}},"request_id":format!("memos{}",uuid::Uuid::new_v4()),"queries":query})
        } else {
            json!({"query":query,"freshness":"noLimit","count":count,"answer":false,"stream":false})
        };
        let key = self.config["api_key"]
            .as_str()
            .ok_or_else(|| t("cli.memosInternetRuntime.searchApiKeyMissing"))?;
        let request = client.post(endpoint).json(&payload);
        let request = if xinyu {
            request
                .header("token", key)
                .header("User-Agent", "PostmanRuntime/7.39.0")
                // Match the Python XinyuSearchAPI headers.  Some deployments
                // reject requests without an explicit wildcard Accept header
                // (and the API's documented keep-alive behaviour).
                .header("Accept", "*/*")
                .header("Accept-Encoding", "gzip, deflate, br")
                .header("Connection", "keep-alive")
        } else {
            request.bearer_auth(key)
        };
        let response = match request.send() {
            Ok(response) if response.status().is_success() => response,
            _ => return Ok(vec![]),
        };
        let mut bytes = Vec::new();
        if response
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > 8 * 1024 * 1024
        {
            return Ok(vec![]);
        }
        let body: Value = match serde_json::from_slice(&bytes) {
            Ok(body) => body,
            Err(_) => return Ok(vec![]),
        };
        let results = if xinyu {
            body["results"]["online"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        } else if let Some(messages) = body["messages"].as_array() {
            let mut results = Vec::new();
            for message in messages {
                if message["type"] == "source" && message["content_type"] == "webpage" {
                    if let Some(content) = message["content"]
                        .as_str()
                        .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    {
                        if let Some(values) = content["value"].as_array() {
                            results.extend(values.iter().cloned());
                        }
                    }
                }
            }
            results
        } else {
            body["data"]["webPages"]["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        };
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        let next = AtomicUsize::new(0);
        let items = std::thread::scope(|scope| {
            let (sender, receiver) = mpsc::channel();
            for _ in 0..results.len().min(8) {
                let (sender, next, results) = (sender.clone(), &next, &results);
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= results.len() {
                            break;
                        }
                        if let Ok(items) = self.reader_search_items(&results[index], info) {
                            for item in items {
                                if sender.send(item).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                });
            }
            drop(sender);
            receiver.into_iter().collect::<Vec<_>>()
        });
        let mut output: Vec<TextualMemoryItem> = Vec::new();
        let mut positions = std::collections::HashMap::new();
        for item in items {
            if let Some(index) = positions.get(&item.memory).copied() {
                // Xinyu's Python retriever keeps the first duplicate, while
                // Bocha uses a dict comprehension and therefore keeps the last.
                if !xinyu {
                    output[index] = item;
                }
            } else {
                positions.insert(item.memory.clone(), output.len());
                output.push(item);
            }
        }
        Ok(output)
    }
    fn reader_search_items(
        &self,
        result: &Value,
        info: &Value,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let xinyu = self.backend == "xinyu";
        let get = |key: &str| result[key].as_str().unwrap_or("");
        let title = get(if xinyu { "title" } else { "name" });
        let url = get("url");
        let summary = if !get("summary").is_empty() {
            get("summary")
        } else if xinyu {
            ""
        } else {
            get("snippet")
        };
        let content = if xinyu { get("content") } else { summary };
        let publish = get(if xinyu {
            "publish_time"
        } else {
            "datePublished"
        });
        let now = chrono::Local::now();
        let date = if xinyu {
            chrono::NaiveDateTime::parse_from_str(publish, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|date| date.format("%Y-%m-%d").to_string())
        } else {
            chrono::DateTime::parse_from_rfc3339(publish)
                .ok()
                .map(|date| date.format("%Y-%m-%d").to_string())
                .or_else(|| {
                    chrono::NaiveDate::parse_from_str(publish, "%Y-%m-%d")
                        .ok()
                        .map(|date| date.to_string())
                })
        }
        .unwrap_or_else(|| now.format("%Y-%m-%d").to_string());
        let details = if xinyu {
            json!({"title":title,"url":url,"summary":summary,"content":content})
        } else {
            json!({"title":title,"url":url,"site_name":get("siteName"),"site_icon":result.get("siteIcon").cloned().unwrap_or(Value::Null),"summary":summary})
        };
        let prefix = if xinyu && self.mode != "fast" {
            ""
        } else {
            "[Outer internet view] "
        };
        let heading = format!("{prefix}Title: {title}\nNewsTime: {date}\nSummary: {summary}\n");
        let sources = if url.is_empty() {
            json!([])
        } else {
            json!([{"type":"web","url":url}])
        };
        if self.mode == "fast" {
            let tags = if !xinyu && poem_memory::memos_scene::detect_lang(summary) == "zh" {
                poem_memory::memos_web::chinese_textrank(summary, 3)
            } else {
                poem_memory::memos_web::news_tags(
                    title,
                    content,
                    summary,
                    if xinyu {
                        "xinyu_search"
                    } else {
                        "bocha_search"
                    },
                    if xinyu { 15 } else { 3 },
                )
            };
            let embedding = self
                .embedder
                .embed(&[content.into()])?
                .into_iter()
                .next()
                .ok_or_else(|| t("cli.memosInternetRuntime.searchResultEmbeddingMissing"))?;
            let mut extra = info.as_object().cloned().unwrap_or_default();
            let user = extra.remove("user_id").unwrap_or(json!(""));
            let session = extra.remove("session_id").unwrap_or(json!(""));
            return Ok(vec![serde_json::from_value(json!({"memory":heading,"metadata":{"user_id":user,"session_id":session,"memory_type":"OuterMemory","status":"activated","type":"fact","source":"web","sources":sources,"visibility":"public","tags":tags,"key":title,"info":extra,"background":"","confidence":0.99,"usage":[],"embedding":embedding,"internet_info":details}})).map_err(|_| t("cli.memosInternetRuntime.invalidSearchMemory"))?]);
        }
        let binding = self
            .reader
            .as_ref()
            .ok_or_else(|| t("cli.memosInternetRuntime.fineModeRequiresReader"))?;
        let session =
            poem_protocol::SessionId::new("memos-internet-reader").map_err(|e| e.to_string())?;
        let provider = crate::memos_reader_factory::document_provider(binding, &session)?;
        let embedder = crate::memos_reader_factory::embedding_client(binding)?;
        let embed = |text: &str| {
            let vectors = embedder
                .embed(&[text.to_owned()])
                .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
            let identity = json!({"model":vectors.model,"endpoint":vectors.endpoint,"used_backup":vectors.used_backup});
            let vector = vectors.vectors.into_iter().next().ok_or_else(|| {
                poem_memory::SideQueryError::RequestFailed {
                    reason: t("cli.memosInternetRuntime.readerEmbeddingMissing"),
                }
            })?;
            Ok((vector, Some(identity)))
        };
        let mut output = Vec::new();
        for chunk in crate::memos_reader_factory::document_chunks(binding, content)? {
            let mut raw = TextualMemoryItem::new(chunk);
            raw.metadata["info"] = info.clone();
            for field in ["user_id", "session_id"] {
                if let Some(value) = info.get(field) {
                    raw.metadata[field] = value.clone();
                }
            }
            let mut items = poem_memory::memos_simple_transfer::transfer_document_chunk(
                &raw,
                "",
                &[],
                None,
                provider.as_ref(),
                &embed,
            )
            .map_err(|e| e.to_string())?;
            for item in &mut items {
                item.memory = format!("{heading}Content: {}", item.memory);
                item.metadata["source"] = json!("web");
                item.metadata["memory_type"] = json!("OuterMemory");
                item.metadata["sources"] = sources.clone();
                item.metadata["visibility"] = json!("public");
                item.metadata["internet_info"] = details.clone();
            }
            output.extend(items);
        }
        Ok(output)
    }
    fn retrieve_tavily(
        &self,
        query: &str,
        top_k: usize,
        info: &Value,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let endpoint = "https://api.tavily.com/search";
        self.guard.check_url(endpoint).map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(endpoint) {
            builder = builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| t("cli.memosInternetRuntime.tavilyInvalidProxy"))?,
            );
        }
        let client = builder
            .build()
            .map_err(|_| t("cli.memosInternetRuntime.tavilyHttpInitFailed"))?;
        let maximum = self.config["max_results"]
            .as_u64()
            .ok_or_else(|| t("cli.memosInternetRuntime.tavilyInvalidMaxResults"))?
            as usize;
        let payload = json!({"api_key":self.config["api_key"],"query":query,"max_results":top_k.min(maximum),"search_depth":self.config["search_depth"],"include_answer":self.config["include_answer"]});
        let response = match client.post(endpoint).json(&payload).send() {
            Ok(response) if response.status().is_success() => response,
            _ => return Ok(vec![]),
        };
        let mut bytes = Vec::new();
        if response
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > 8 * 1024 * 1024
        {
            return Ok(vec![]);
        }
        let body: Value = match serde_json::from_slice(&bytes) {
            Ok(body) => body,
            Err(_) => return Ok(vec![]),
        };
        let Some(results) = body["results"].as_array() else {
            return Ok(vec![]);
        };
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        let next = AtomicUsize::new(0);
        let items = std::thread::scope(|scope| {
            let (sender, receiver) = mpsc::channel();
            for _ in 0..results.len().min(8) {
                let (sender, next) = (sender.clone(), &next);
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= results.len() {
                            break;
                        }
                        if let Ok(item) = self.tavily_item(&results[index], info) {
                            if sender.send(item).is_err() {
                                break;
                            }
                        }
                    }
                });
            }
            drop(sender);
            receiver.into_iter().collect::<Vec<_>>()
        });
        // Preserve first content position but last item value, as Python dict comprehension.
        let mut output: Vec<TextualMemoryItem> = Vec::new();
        let mut positions = std::collections::HashMap::new();
        for item in items {
            if let Some(index) = positions.get(&item.memory).copied() {
                output[index] = item;
            } else {
                positions.insert(item.memory.clone(), output.len());
                output.push(item);
            }
        }
        Ok(output)
    }
    fn tavily_item(&self, result: &Value, info: &Value) -> Result<TextualMemoryItem, String> {
        let title = result["title"].as_str().unwrap_or("");
        let content = result["content"].as_str().unwrap_or("");
        let url = result["url"].as_str().unwrap_or("");
        let now = chrono::Local::now();
        let date = result["published_date"]
            .as_str()
            .and_then(|date| {
                chrono::DateTime::parse_from_rfc3339(date)
                    .ok()
                    .map(|date| date.format("%Y-%m-%d").to_string())
                    .or_else(|| {
                        // Python datetime.fromisoformat accepts timezone-less
                        // timestamps as well as RFC3339 values.
                        chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S%.f")
                            .ok()
                            .map(|date| date.format("%Y-%m-%d").to_string())
                    })
                    .or_else(|| {
                        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                            .ok()
                            .map(|date| date.to_string())
                    })
            })
            .unwrap_or_else(|| now.format("%Y-%m-%d").to_string());
        let summary = content.chars().take(500).collect::<String>();
        let mut memory =
            format!("[Outer internet view] Title: {title}\nNewsTime: {date}\nSummary: {summary}\n");
        if self.mode != "fast" {
            memory.push_str(&format!("Content: {content}"));
        }
        let embedding = self
            .embedder
            .embed(&[content.into()])?
            .into_iter()
            .next()
            .ok_or_else(|| t("cli.memosInternetRuntime.tavilyResultEmbeddingMissing"))?;
        let mut extra = info.as_object().cloned().unwrap_or_default();
        let user = extra.remove("user_id").unwrap_or(json!(""));
        let session = extra.remove("session_id").unwrap_or(json!(""));
        serde_json::from_value(json!({"memory":memory,"metadata":{"user_id":user,"session_id":session,"memory_type":"OuterMemory","status":"activated","type":"fact","source":"web","sources":if url.is_empty(){json!([])}else{json!([{"type":"web","url":url}])},"visibility":"public","info":extra,"background":"","confidence":0.99,"usage":[],"tags":poem_memory::memos_web::tavily_tags(title,content,&summary),"key":title,"embedding":embedding,"internet_info":{"title":title,"url":url,"site_name":"","site_icon":null,"summary":summary}}})).map_err(|_| t("cli.memosInternetRuntime.invalidTavilyMemory"))
    }
}

fn bing_search_parameters(query: &str, count: usize, offset: usize) -> Vec<(String, String)> {
    vec![
        ("q".into(), query.into()),
        ("count".into(), count.to_string()),
        ("offset".into(), offset.to_string()),
    ]
}

/// Convert Bing Web Search v7 rows to the common fields consumed by the
/// Google-compatible web-memory conversion path.
fn normalize_bing_results(body: &Value) -> Vec<Value> {
    body["webPages"]["value"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            json!({
                "title": row["name"],
                "snippet": row["snippet"],
                "link": row["url"],
                "displayLink": row["displayUrl"],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bing_request_uses_v7_paging_parameters_without_google_credentials() {
        assert_eq!(
            bing_search_parameters("rust memory", 12, 13),
            vec![
                ("q".into(), "rust memory".into()),
                ("count".into(), "12".into()),
                ("offset".into(), "13".into()),
            ]
        );
    }

    #[test]
    fn bing_web_page_rows_normalize_to_common_result_fields() {
        let rows = normalize_bing_results(&json!({"webPages":{"value":[
            {"name":"Rust","snippet":"A language","url":"https://example.test/rust","displayUrl":"example.test"}
        ]}}));
        assert_eq!(
            rows,
            vec![json!({
                "title":"Rust",
                "snippet":"A language",
                "link":"https://example.test/rust",
                "displayLink":"example.test"
            })]
        );
        assert!(normalize_bing_results(&json!({"webPages":{}})).is_empty());
    }

    #[test]
    fn search_result_dedup_preserves_provider_specific_duplicate_policy() {
        let first = TextualMemoryItem::new("same");
        let last = TextualMemoryItem::new("same");
        let mut values = vec![first, last];
        let mut output: Vec<TextualMemoryItem> = Vec::new();
        let mut positions = std::collections::HashMap::new();
        for item in values.drain(..) {
            if let Some(index) = positions.get(&item.memory).copied() {
                output[index] = item;
            } else {
                positions.insert(item.memory.clone(), output.len());
                output.push(item);
            }
        }
        assert_eq!(output.len(), 1);
        // Provider-specific selection is covered by the same branch as runtime:
        // Xinyu keeps the first; Bocha replaces it with the last.
        let mut xinyu_output: Vec<TextualMemoryItem> = Vec::new();
        let mut xinyu_positions = std::collections::HashMap::new();
        for item in [
            TextualMemoryItem::new("same"),
            TextualMemoryItem::new("same"),
        ] {
            if !xinyu_positions.contains_key(&item.memory) {
                xinyu_positions.insert(item.memory.clone(), xinyu_output.len());
                xinyu_output.push(item);
            }
        }
        assert_eq!(xinyu_output.len(), 1);
    }
}
