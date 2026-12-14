//! Configured main-model binding for MultiModalStruct string extraction.
use crate::memos_reader_factory::ReaderBinding;
use poem_i18n::t;
use poem_memory::{SideQueryError, memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::Value;

/// The caller owns authorization, source validation and atomic persistence.
/// Hooks implement the original version/after-extraction extension points.
pub fn extract_with_embedding(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    fast_items: &[TextualMemoryItem],
    info: &Value,
    user_context: Option<&UserContext>,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
    hooks: &dyn poem_memory::memos_multimodal_fine::Hooks,
) -> Result<Vec<TextualMemoryItem>, String> {
    let config = binding
        .config
        .as_ref()
        .ok_or_else(|| t("cli.memosMultimodalFine.requiresReaderConfig"))?;
    if config.backend != "multimodal_struct" {
        return Err(t("cli.memosMultimodalFine.requiresMultimodalStruct"));
    }
    let mut information = info
        .as_object()
        .cloned()
        .ok_or_else(|| t("cli.memosMultimodalFine.infoNotObject"))?;
    let tags = information.remove("custom_tags");
    let tags: Vec<String> = match tags {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => serde_json::from_value(value)
            .map_err(|_| t("cli.memosMultimodalFine.customTagsNotList"))?,
    };
    if fast_items.iter().all(|item| item.memory.trim().is_empty()) {
        return Ok(Vec::new());
    }
    let model = crate::memos_reader_factory::provider(binding, session)?;
    Ok(poem_memory::memos_multimodal_fine::process(
        fast_items,
        &information,
        &poem_memory::memos_multimodal_fine::Options {
            custom_tags: &tags,
            remove_example: config.remove_prompt_example(),
            save_rawfile: config.chunker.common.save_rawfile,
            version_enabled: config.memory_version_enabled(),
            user_context,
        },
        model.as_ref(),
        embed,
        hooks,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_http_uses_main_model_and_keeps_trusted_embedding_identity() {
        let response = r#"{"memory list":[{"key":"drink","value":"likes tea","memory_type":"UserMemory","tags":["drink"]}]}"#;
        let (endpoint, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"choices":[{"message":{"content":response}}]}),
        );
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        context.timeout = std::time::Duration::from_secs(3);
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(endpoint.clone());
        context.runtime_config.project.api.api_key = Some("main-key".into());
        context.runtime_config.project.api.model = Some("main-fine-model".into());
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{
            "llm":{"backend":"openai","config":{"api_key":"main-key","api_base":endpoint,"model_name_or_path":"main-fine-model","rate_limit":{"enabled":false}}},
            "general_llm":{"backend":"openai","config":{"api_key":"unused","api_base":"http://127.0.0.1:9","model_name_or_path":"must-not-be-used","rate_limit":{"enabled":false}}},
            "embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"unused","base_url":"http://127.0.0.1:9","model_name_or_path":"embed"}},
            "chunker":{"backend":"sentence","config":{}},"remove_prompt_example":true
        }}));
        let binding = crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
        let mut raw = TextualMemoryItem::new("user: likes tea");
        raw.metadata = json!({"sources":[{"type":"chat","role":"user","content":"likes tea","lang":"en"}],"file_ids":[]});
        let session = poem_protocol::SessionId::new("fine-main").unwrap();
        let result = extract_with_embedding(&binding,&session,&[raw],
            &json!({"user_id":"u","session_id":"fine-main","custom_tags":["drink"],"origin":"trusted"}),None,
            &|text| { assert_eq!(text,"likes tea"); Ok((vec![0.25,0.75],Some(json!({"model":"actual-embed","version":"v1"})))) },
            &poem_memory::memos_multimodal_fine::NoHooks).unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("main-fine-model"));
        assert!(!request.contains("must-not-be-used"));
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].metadata["embedding_identity"]["model"],
            "actual-embed"
        );
        assert_eq!(result[0].metadata["info"]["origin"], "trusted");
        assert!(result[0].metadata["info"].get("custom_tags").is_none());
    }
}
