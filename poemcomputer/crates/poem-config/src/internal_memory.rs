//! Runtime policy for the embedded desktop/CLI memory subsystem.
//! Does not rewrite settings or delete local/remote records.
use crate::ProjectConfig;
use serde_json::{Value, json};

/// Rebind transport/model identity while retaining portable generation options.
/// Provider-specific options cannot be copied into the OpenAI parser, which
/// rejects unknown fields; these common fields have the same schema there.
fn shared_model(previous: Option<&Value>, template: &Value) -> Value {
    // A local tensor model is an execution capability, not an independent
    // HTTP credential. Replacing it would silently discard native inference
    // and activation/KV semantics.
    if let Some(previous) = previous.filter(|value| value["backend"] == "huggingface") {
        return previous.clone();
    }
    let mut model = template.clone();
    if let Some(roles) = previous.and_then(|value| value.get("roles")) {
        model["roles"] = roles.clone();
    }

    if let Some(config) = previous.and_then(|value| value.get("config")) {
        for field in [
            "temperature",
            "max_tokens",
            "top_p",
            "top_k",
            "remove_think_prefix",
        ] {
            if let Some(value) = config.get(field) {
                model["config"][field] = value.clone();
            }
        }
    }
    model
}

pub fn apply(project: &mut ProjectConfig) {
    let api = &project.api;
    let provider = match api.provider.as_deref() {
        Some("ollama") => "ollama",
        Some("azure") => "azure",
        Some("ark") => "ark",
        _ => "openai",
    };
    let model = json!({"backend":"openai","config":{
        "model_name_or_path":api.model.as_deref().unwrap_or("poem-default"),
        "api_base":api.base_url.as_deref().unwrap_or(""),
        "api_key":"",
        "max_tokens":api.max_tokens.unwrap_or(8192)
    }});
    let extra = &mut project.legacy_extra;
    extra.insert("memoryInternal".into(), json!(true));
    // Embedded invocation changes the service entry point, not the storage,
    // ranking or scheduler algorithms selected by the application. Preserve
    // their configuration, including remote dependencies when configured.
    for field in ["memoryRecallLlm", "memoryProcessLlm", "memoryStructureLlm"] {
        if extra.contains_key(field) || api.model.is_some() {
            let bound = shared_model(extra.get(field), &model);
            extra.insert(field.into(), bound);
        }
    }
    if let Some(embedding) = extra
        .get_mut("memoryEmbedding")
        .and_then(Value::as_object_mut)
    {
        for key in ["baseUrl", "apiKey", "headers"] {
            embedding.remove(key);
        }
        embedding.insert("provider".into(), json!(provider));
    }
    if let Some(scheduler) = extra
        .get_mut("memoryScheduler")
        .and_then(Value::as_object_mut)
    {
        scheduler
            .entry("graph_optimization_target")
            .or_insert_with(|| json!("canonical"));
    }
    // Reader parsing retains chunking and extraction options, but never carries
    // an independent transport or backup credential into embedded execution.
    for key in [
        "memoryReader",
        "memoryCubeReader",
        "memoryCubeExtractionReader",
    ] {
        if let Some(reader) = extra
            .get_mut(key)
            .and_then(|v| v.get_mut("config"))
            .and_then(Value::as_object_mut)
        {
            let bound = shared_model(reader.get("llm"), &model);
            reader.insert("llm".into(), bound);
            for field in [
                "document_parser_llm",
                "preference_extractor_llm",
                "general_llm",
                "image_parser_llm",
            ] {
                if reader.contains_key(field) {
                    let bound = shared_model(reader.get(field), &model);
                    reader.insert(field.into(), bound);
                }
            }
            if let Some(embedder) = reader.get_mut("embedder") {
                if !matches!(
                    embedder["backend"].as_str(),
                    Some("universal_api" | "ark" | "ollama")
                ) {
                    // Preserve local/other algorithms for their own factory;
                    // never disguise an unsupported embedder as a remote API.
                    continue;
                }
                let previous = embedder.get("config").cloned().unwrap_or(json!({}));
                let mut shared = serde_json::Map::new();
                for field in ["model_name_or_path", "embedding_dims", "max_tokens"] {
                    if let Some(value) = previous.get(field) {
                        shared.insert(field.into(), value.clone());
                    }
                }
                shared.insert(
                    "provider".into(),
                    json!(if provider == "azure" {
                        "azure"
                    } else {
                        "openai"
                    }),
                );
                // Required by the legacy parser only. Execution resolves current
                // API settings instead of these placeholder transport values.
                shared.insert("api_key".into(), json!(""));
                shared.insert(
                    "base_url".into(),
                    json!(api.base_url.as_deref().unwrap_or("")),
                );
                if embedder["backend"] == "ark" {
                    shared.remove("provider");
                    shared.remove("base_url");
                    shared.insert(
                        "api_base".into(),
                        json!(api.base_url.as_deref().unwrap_or("")),
                    );
                    for field in ["chunk_size", "multi_modal"] {
                        if let Some(value) = previous.get(field) {
                            shared.insert(field.into(), value.clone());
                        }
                    }
                    *embedder = json!({"backend":"ark","config":shared});
                } else {
                    *embedder = json!({"backend":"universal_api","config":shared});
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_rebinding_preserves_operation_role_models() {
        let bound = shared_model(
            Some(
                &json!({"backend":"openai","roles":{"dream":"dream-model"},"config":{"api_key":"old"}}),
            ),
            &json!({"backend":"openai","config":{"model_name_or_path":"chat","api_key":""}}),
        );
        assert_eq!(bound["roles"]["dream"], "dream-model");
        assert_eq!(bound["config"]["api_key"], "");
    }

    #[test]
    fn embedded_memory_preserves_native_model_and_embedding_algorithms() {
        let mut project = ProjectConfig::default();
        let llm = json!({"backend":"huggingface","config":{"model_name_or_path":"local/model","do_sample":true,"top_k":17}});
        let embedder = json!({"backend":"sentence_transformer","config":{"model_name_or_path":"local/embedding","embedding_dims":384}});
        project
            .legacy_extra
            .insert("memoryRecallLlm".into(), llm.clone());
        project.legacy_extra.insert(
            "memoryReader".into(),
            json!({"backend":"simple_struct","config":{"llm":llm,"embedder":embedder}}),
        );
        apply(&mut project);
        assert_eq!(project.legacy_extra["memoryRecallLlm"], llm);
        assert_eq!(project.legacy_extra["memoryReader"]["config"]["llm"], llm);
        assert_eq!(
            project.legacy_extra["memoryReader"]["config"]["embedder"],
            embedder
        );
        let once = project.legacy_extra.clone();
        apply(&mut project);
        assert_eq!(project.legacy_extra, once);
    }
    #[test]
    fn embedded_memory_preserves_backends_and_reuses_api_without_rewriting_input() {
        let mut project = ProjectConfig::default();
        project.api.base_url = Some("http://current-model/v1".into());
        project.api.api_key = Some("current-key".into());
        project.legacy_extra.insert(
            "memoryVector".into(),
            json!({"endpoint":"http://old-vector"}),
        );
        project.legacy_extra.insert("memoryEmbedding".into(), json!({"model":"embedding-model","dimensions":2,"baseUrl":"http://old-model","apiKey":"old-key","headers":{"authorization":"old"}}));
        project.legacy_extra.insert("memoryScheduler".into(), json!({"enabled":true,"transport":{"backend":"redis"},"activation":{"backend":"vllm_kv_cache","config":{}}}));
        project.legacy_extra.insert(
            "memoryReranker".into(),
            json!({"backend":"cosine_local","config":{"temperature":0.5}}),
        );
        project.legacy_extra.insert("memoryProcessLlm".into(), json!({"backend":"openai","config":{"model_name_or_path":"old","temperature":0.2,"max_tokens":512,"top_p":0.8}}));
        let original = project.clone();
        apply(&mut project);
        assert_eq!(
            project.legacy_extra["memoryProcessLlm"]["config"]["temperature"],
            0.2
        );
        assert_eq!(
            project.legacy_extra["memoryProcessLlm"]["config"]["max_tokens"],
            512
        );
        assert_eq!(
            project.legacy_extra["memoryProcessLlm"]["config"]["top_p"],
            0.8
        );
        for field in ["memoryVector", "memoryReranker"] {
            assert_eq!(project.legacy_extra[field], original.legacy_extra[field]);
        }
        let embedding = &project.legacy_extra["memoryEmbedding"];
        assert_eq!(embedding["model"], "embedding-model");
        assert_eq!(embedding["dimensions"], 2);
        assert!(embedding.get("apiKey").is_none());
        assert!(embedding.get("baseUrl").is_none());
        assert!(embedding.get("headers").is_none());
        let scheduler = &project.legacy_extra["memoryScheduler"];
        assert_eq!(
            scheduler["transport"],
            original.legacy_extra["memoryScheduler"]["transport"]
        );
        assert_eq!(scheduler["activation"]["backend"], "vllm_kv_cache");
        assert_eq!(scheduler["graph_optimization_target"], "canonical");
        assert_eq!(
            original.legacy_extra["memoryEmbedding"]["apiKey"],
            "old-key"
        );
        let once = project.legacy_extra.clone();
        apply(&mut project);
        assert_eq!(project.legacy_extra, once);
        project.legacy_extra.get_mut("memoryScheduler").unwrap()["graph_optimization_target"] =
            json!("configured-target");
        apply(&mut project);
        assert_eq!(
            project.legacy_extra["memoryScheduler"]["graph_optimization_target"],
            "configured-target"
        );
    }
}
