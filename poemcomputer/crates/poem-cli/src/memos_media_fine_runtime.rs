//! Guarded per-source media transfer. Returns staged records for the caller's transaction.
use crate::memos_reader_factory::ReaderBinding;
use poem_i18n::t;
use poem_memory::{
    memos::TextualMemoryItem, memos_media_fine::Embed, memos_scheduler::UserContext,
};
use serde_json::{Value, json};
pub fn process_source_with_embedding(
    binding: &ReaderBinding,
    _session: &poem_protocol::SessionId,
    source: &Value,
    contexts: &[TextualMemoryItem],
    info: &Value,
    tags: &[String],
    context: Option<&UserContext>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let kind = poem_memory::memos_multimodal_dispatch::classify_source(source);
    if !matches!(
        kind,
        Some(
            poem_memory::memos_multimodal_dispatch::ParserKind::Image
                | poem_memory::memos_multimodal_dispatch::ParserKind::File
        )
    ) {
        return Ok(Vec::new());
    }
    let config = binding
        .config
        .as_ref()
        .ok_or_else(|| t("cli.memosMediaFineRuntime.readerNotConfigured"))?;
    let message = poem_memory::memos_multimodal_dispatch::rebuild(source)?;
    let guard = crate::runtime::model_api_network_guard(&binding.context);
    if kind == Some(poem_memory::memos_multimodal_dispatch::ParserKind::Image) {
        let image = poem_memory::memos_image_reader::source(&message)?;
        let url = image["url"]
            .as_str()
            .ok_or_else(|| t("cli.memosMediaFineRuntime.missingImageUrl"))?;
        if url.starts_with("data:image/") {
            poem_memory::memos_image_reader::validate_data_url(url)?;
        } else if url.starts_with("https://") || url.starts_with("http://") {
            guard.check_url(url).map_err(|e| e.to_string())?;
        } else {
            return Err(t("cli.memosMediaFineRuntime.imageTransferUnguarded"));
        }
        let model = binding.factory.get(config.vision_model())?;
        let generate = |messages: &Value| match model.generate_for_operation(
            "memory_extract",
            messages,
            &Default::default(),
        )? {
            poem_memory::memos_openai::Completion::Text(text) => Ok(text),
            _ => Err(t("cli.memosMediaFineRuntime.imageModelToolCalls")),
        };
        return poem_memory::memos_media_fine::image_fine(
            &message,
            &contexts
                .iter()
                .map(|i| i.memory.clone())
                .collect::<Vec<_>>(),
            source["lang"].as_str(),
            info,
            context,
            Some(&generate),
            embed,
        );
    }
    // Upstream fine file parser implements remote downloads; its local/base64 handlers
    // deliberately return no content. Preserve those placeholders in this path.
    let Some(data) = message["file"]["file_data"].as_str() else {
        return Ok(Vec::new());
    };
    let url = data.strip_prefix('@').unwrap_or(data);
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Ok(Vec::new());
    }
    guard.check_url(url).map_err(|e| e.to_string())?;
    let parsed = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    let filename = message["file"]["filename"].as_str().unwrap_or("");
    let serialized = config.to_value();
    let direct = serialized["config"]
        .get("direct_markdown_hostnames")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| {
            std::env::var("FILE_PARSER_DIRECT_MARKDOWN_HOSTNAMES")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        });
    let is_md = direct
        .iter()
        .any(|host| host == parsed.host_str().unwrap_or(""))
        || [filename, parsed.path()].iter().any(|v| {
            [".md", ".markdown", ".txt"]
                .iter()
                .any(|ext| v.to_lowercase().ends_with(ext))
        });
    let mut text = crate::memos_reader_runtime::read_file_payload(
        &binding.context,
        poem_memory::memos_file_content::FilePayload::Remote(url.into()),
    )
    .unwrap_or_else(|_| format!("[File URL download failed: {url}]"));
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let sibling = contexts
        .iter()
        .flat_map(|item| item.metadata["sources"].as_array().into_iter().flatten())
        .filter(|s| s["type"] == "chat")
        .filter_map(|s| s["content"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n");
    let mut document_context = sibling.clone();
    if is_md {
        let headers = poem_memory::memos_markdown_context::extract_headers(&text);
        if let Some(doc) = poem_memory::memos_markdown_context::document_context(&headers, filename)
        {
            document_context = if sibling.is_empty() {
                doc
            } else {
                format!("Related message context:\n{sibling}\n\n{doc}")
            };
        }
        let image_model = binding.factory.get(config.vision_model())?;
        let requests = poem_memory::memos_markdown_images::extract(&text);
        for request in requests.iter().rev() {
            let analyzed = (|| -> Result<Vec<String>, String> {
                if request.url.starts_with("data:image/") {
                    poem_memory::memos_image_reader::validate_data_url(&request.url)?;
                } else if request.url.starts_with("http://") || request.url.starts_with("https://")
                {
                    guard.check_url(&request.url).map_err(|e| e.to_string())?;
                } else {
                    return Err(t("cli.memosMediaFineRuntime.inlineImageUnguarded"));
                }
                let image = json!({"type":"image_url","image_url":{"url":request.url}});
                let generate = |messages: &Value| match image_model.generate_for_operation(
                    "memory_extract",
                    messages,
                    &Default::default(),
                )? {
                    poem_memory::memos_openai::Completion::Text(text) => Ok(text),
                    _ => Err(t("cli.memosMediaFineRuntime.imageModelToolCalls")),
                };
                // Replacement consumes only text; upstream still computes embeddings here.
                let items = poem_memory::memos_media_fine::image_fine(
                    &image,
                    &contexts
                        .iter()
                        .map(|item| item.memory.clone())
                        .collect::<Vec<_>>(),
                    source["lang"].as_str(),
                    info,
                    context,
                    Some(&generate),
                    embed,
                )?;
                Ok(items.into_iter().map(|i| i.memory).collect())
            })();
            if let Ok(values) = analyzed {
                let headings = if request.headings.is_empty() {
                    String::new()
                } else {
                    format!("[Section: {}]\n\n", request.headings.join(" > "))
                };
                let replacement = if values.is_empty() {
                    format!(
                        "{headings}[Image: {} - No content extracted]\n",
                        request.url
                    )
                } else {
                    format!(
                        "{headings}[Image Content from {}]:\n{}\n",
                        request.url,
                        values.join("\n")
                    )
                };
                text.replace_range(request.byte_start..request.byte_end, &replacement);
            }
        }
    }
    let splitters = poem_memory::memos_chunker::DocumentTextSplitters::from_environment(
        &std::env::vars().collect(),
    )?;
    let chunks = splitters.chunk(&text, is_md);
    let model = config
        .document_parser_llm
        .as_ref()
        .map(|config| binding.factory.get(config))
        .transpose()?;
    let generate = |messages: &Value| match model
        .as_ref()
        .ok_or_else(|| t("cli.memosMediaFineRuntime.documentModelUnavailable"))?
        .generate_for_operation("memory_extract", messages, &Default::default())?
    {
        poem_memory::memos_openai::Completion::Text(text) => Ok(text),
        _ => Err(t("cli.memosMediaFineRuntime.documentModelToolCalls")),
    };
    poem_memory::memos_media_fine::file_fine_parsed(
        &message,
        &text,
        &chunks,
        info,
        context,
        tags,
        Some(&document_context),
        model
            .as_ref()
            .map(|_| &generate as &dyn Fn(&Value) -> Result<String, String>),
        embed,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_http_vision_uses_shared_model_and_preserves_identity() {
        let (endpoint, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"visual fact\",\"memory_type\":\"用户记忆\"}]}"}}]}),
        );
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        context.timeout = std::time::Duration::from_secs(3);
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(endpoint.clone());
        context.runtime_config.project.api.api_key = Some("shared-key".into());
        context.runtime_config.project.api.model = Some("shared-vision".into());
        let model = |name: &str, base: &str| json!({"backend":"openai","config":{"api_key":"test","api_base":base,"model_name_or_path":name,"rate_limit":{"enabled":false}}});
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{"llm":model("main-unused","http://127.0.0.1:9"),"image_parser_llm":model("dedicated-vision",&endpoint),"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"unused","base_url":"http://127.0.0.1:9","model_name_or_path":"embed"}},"chunker":{"backend":"sentence","config":{}}}}));
        let binding = crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
        let source = json!({"type":"image","url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=","detail":"high","content":"image"});
        let mut raw = TextualMemoryItem::new("用户绘画");
        raw.metadata = json!({"sources":[source]});
        let result = process_source_with_embedding(
            &binding,
            &poem_protocol::SessionId::new("s").unwrap(),
            &source,
            &[raw],
            &json!({"user_id":"u","session_id":"s"}),
            &[],
            None,
            &|text| {
                assert_eq!(text, "visual fact");
                Ok((
                    vec![0.2, 0.8],
                    Some(json!({"model":"actual-vector","version":"v1"})),
                ))
            },
        )
        .unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("shared-vision"));
        assert!(request.contains("shared-key"));
        assert!(!request.contains("dedicated-vision"));
        assert!(request.contains("image_url"));
        assert!(!request.contains("main-unused"));
        assert_eq!(result[0].metadata["memory_type"], "UserMemory");
        assert_eq!(result[0].metadata["sources"][0]["lang"], "zh");
        assert_eq!(
            result[0].metadata["embedding_identity"]["model"],
            "actual-vector"
        );
    }
}
