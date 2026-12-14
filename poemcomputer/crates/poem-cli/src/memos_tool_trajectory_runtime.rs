//! Production general-model and embedding binding for tool trajectory fine extraction.
use crate::memos_reader_factory::ReaderBinding;
use poem_i18n::t;
use poem_memory::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
    memos_tool_trajectory::ToolTrajectoryReport,
};
use serde_json::{Value, json};

struct GeneralModel(std::sync::Arc<crate::memos_llm_factory::ModelLlm>);
impl SideQueryProvider for GeneralModel {
    fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError> {
        if !system.is_empty() {
            return Err(SideQueryError::ParseFailed {
                reason: t("cli.memosToolTrajectory.expectsOneUserPrompt"),
            });
        }
        match self
            .0
            .generate_for_operation(
                "memory_extract",
                &json!([{"role":"user","content":user}]),
                &Default::default(),
            )
            .map_err(|reason| SideQueryError::RequestFailed { reason })?
        {
            poem_memory::memos_openai::Completion::Text(text) => Ok(text),
            poem_memory::memos_openai::Completion::ToolCalls(_) => {
                Err(SideQueryError::ParseFailed {
                    reason: t("cli.memosToolTrajectory.modelReturnedToolCalls"),
                })
            }
        }
    }
}
/// Host integration entry: embedding callback has the same signature as the
/// existing reader's canonical callback and preserves its actual identity.
pub fn extract_with_embedding(
    binding: &ReaderBinding,
    fast_items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<ToolTrajectoryReport, String> {
    if !info.is_object() {
        return Err(t("cli.memosToolTrajectory.infoMustBeObject"));
    }
    if !fast_items
        .iter()
        .any(|item| poem_memory::memos_tool_trajectory::is_candidate(&item.memory))
    {
        return Ok(ToolTrajectoryReport::default());
    }
    let config = binding
        .config
        .as_ref()
        .ok_or_else(|| t("cli.memosToolTrajectory.requiresReaderModel"))?;
    let model = config.general_model();
    let provider = GeneralModel(binding.factory.get(model)?);
    let mut report = poem_memory::memos_tool_trajectory::process_fine(
        fast_items, info, context, &provider, embed,
    )?;
    for item in &mut report.items {
        item.metadata["tool_trajectory_model"] =
            json!({"backend":model.backend,"model":model.common.model_name_or_path});
    }
    Ok(report)
}
/// Fully bound helper for a ReaderBinding: uses its universal embedder and
/// records the primary/backup model and endpoint-derived version that actually
/// produced each vector, rather than copying the raw memory's old identity.
pub fn extract(
    binding: &ReaderBinding,
    fast_items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
) -> Result<ToolTrajectoryReport, String> {
    if !info.is_object() {
        return Err(t("cli.memosToolTrajectory.infoMustBeObject"));
    }
    if !fast_items
        .iter()
        .any(|item| poem_memory::memos_tool_trajectory::is_candidate(&item.memory))
    {
        return Ok(ToolTrajectoryReport::default());
    }
    let client = crate::memos_reader_factory::embedding_client(binding)?;
    let config = crate::memory::embedding_config(&binding.context)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| t("cli.memosToolTrajectory.embeddingConfigMissing"))?;
    let (_, primary_version) =
        crate::memory::embedding_client(&binding.context, &config).map_err(|e| e.to_string())?;
    extract_with_embedding(binding, fast_items, info, context, &|text| {
        use sha2::{Digest, Sha256};
        let batch = client
            .embed(&[text.to_owned()])
            .map_err(|reason| SideQueryError::RequestFailed { reason })?;
        if batch.vectors.len() != 1 {
            return Err(SideQueryError::ParseFailed {
                reason: t("cli.memosToolTrajectory.embeddingNotOneVector"),
            });
        }
        let version = if batch.used_backup {
            format!(
                "memos-openai-v1:{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{:?}",
                        batch.endpoint.trim_end_matches("/embeddings"),
                        batch.model,
                        config.dimensions
                    )
                    .as_bytes()
                )
            )
        } else {
            primary_version.clone()
        };
        let identity = json!({"model":batch.model,"version":version});
        Ok((
            batch
                .vectors
                .into_iter()
                .next()
                .expect("one embedding vector"),
            Some(identity),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context(model: &str, embedding: &str) -> crate::CliContext {
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.timeout = std::time::Duration::from_secs(3);
        crate::memos_openai_runtime::tests::select_api(&mut context, model, "actual-general-model");
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{"llm":{"backend":"openai","config":{"api_key":"unused","api_base":"http://127.0.0.1:9","model_name_or_path":"main-fine-tuned","rate_limit":{"enabled":false}}},"general_llm":{"backend":"openai","config":{"api_key":"general-key","api_base":model,"model_name_or_path":"actual-general-model","rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"sentence","config":{}}}}));
        context
    }
    #[test]
    fn real_http_general_model_and_embedding_keep_sources_and_actual_models() {
        let answer = r#"[{"trajectory":"Read report and answer user","correctness":"success","experience":"when reports are requested then read before answering","tool_used_status":[{"used_tool":"read","success_rate":1,"error_type":"","tool_experience":"use path"}]}]"#;
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, json!({"choices":[{"message":{"content":answer}}]}))],
            vec![(200, json!({"data":[{"index":0,"embedding":[0.25,0.75]}]}))],
        );
        let embedding = model.clone();
        let context = context(&model, &embedding);
        let binding = crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
        let mut raw = TextualMemoryItem::new(
            "user: read report\nassistant: [tool_calls]: read(path)\ntool: report contents",
        );
        raw.metadata["sources"] = json!([{"type":"chat","role":"tool","message_id":"actual-source","tool_call_id":"call-real","content":"report contents","file_info":{"chunk_index":4}}]);
        raw.metadata["embedding_identity"] = json!({"model":"old-model","version":"old-version"});
        let user_context: UserContext =
            serde_json::from_value(json!({"manager_user_id":"manager","project_id":"project"}))
                .unwrap();
        let report = extract(
            &binding,
            &[raw],
            &json!({"user_id":"alice","session_id":"s1","origin":"real-upload"}),
            Some(&user_context),
        )
        .unwrap();
        assert!(report.diagnostics.is_empty());
        assert_eq!(report.items.len(), 1);
        let item = &report.items[0];
        assert_eq!(item.metadata["sources"][0]["message_id"], "actual-source");
        assert_eq!(item.metadata["sources"][0]["tool_call_id"], "call-real");
        assert_eq!(item.metadata["sources"][0]["file_info"]["chunk_index"], 4);
        assert_eq!(
            item.metadata["tool_trajectory_model"]["model"],
            "actual-general-model"
        );
        assert_eq!(item.metadata["embedding_identity"]["model"], "actual-embed");
        assert!(
            item.metadata["embedding_identity"]["version"]
                .as_str()
                .unwrap()
                .starts_with("memos-openai-v1:")
        );
        assert_eq!(item.metadata["manager_user_id"], "manager");
        assert_eq!(item.metadata["info"]["origin"], "real-upload");
        assert_eq!(item.metadata["embedding"], json!([0.25, 0.75]));
        let request = model_server.join().unwrap();
        let body: Value =
            serde_json::from_str(request.lines().find(|line| line.starts_with('{')).unwrap())
                .unwrap();
        assert_eq!(body["model"], "actual-general-model");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(
            messages
                .iter()
                .filter(|message| message["role"] == "user")
                .count(),
            1
        );
        assert!(messages.iter().any(|message| {
            message["role"] == "system"
                && message["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Host memory_extract output contract")
        }));
        let user = messages
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            user["content"]
                .as_str()
                .unwrap()
                .contains("tool: report contents")
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: Value = serde_json::from_str(
            request
                .lines()
                .filter(|line| line.starts_with('{'))
                .nth(1)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["model"], "actual-embed");
        assert_eq!(body["input"], json!([item.memory]));
    }
    #[test]
    fn real_http_bad_json_and_no_tool_input_do_not_create_fake_trajectories() {
        let (model, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"choices":[{"message":{"content":"not-json"}}]}),
        );
        let context = context(&model, "http://127.0.0.1:9");
        let binding = crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
        let embed = |_: &str| -> Result<(Vec<f64>, Option<Value>), SideQueryError> {
            panic!("invalid model output must not embed")
        };
        let empty = extract_with_embedding(
            &binding,
            &[TextualMemoryItem::new("user: ordinary text")],
            &json!({}),
            None,
            &embed,
        )
        .unwrap();
        assert!(empty.items.is_empty());
        assert!(empty.diagnostics.is_empty());
        let report = extract_with_embedding(
            &binding,
            &[TextualMemoryItem::new("tool: result")],
            &json!({}),
            None,
            &embed,
        )
        .unwrap();
        assert!(report.items.is_empty());
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].stage, "generation_or_json");
        server.join().unwrap();
    }
}
