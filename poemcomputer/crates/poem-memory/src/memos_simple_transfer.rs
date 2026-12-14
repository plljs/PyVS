//! SimpleStructMemReader chat transfer using upstream Apache-2.0 prompts.
use crate::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
};
use serde_json::{Value, json};
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
pub fn raw_file_chunk(
    raw: &TextualMemoryItem,
    summaries: &[TextualMemoryItem],
    index: usize,
    total: usize,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<TextualMemoryItem, SideQueryError> {
    if summaries.is_empty() || index >= total {
        return Err(invalid(
            "raw file requires summaries and valid chunk ordering",
        ));
    }
    if !raw.metadata.is_object()
        || raw.metadata["sources"]
            .as_array()
            .and_then(|sources| sources.first())
            .is_none_or(|source| !source.is_object())
    {
        return Err(invalid("raw file source metadata missing"));
    }
    let (vector, identity) = embed(&raw.memory)?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err(invalid("raw file embedding must be nonempty and finite"));
    }
    let mut item = TextualMemoryItem::new(&raw.memory);
    item.metadata = raw.metadata.clone();
    item.metadata["memory_type"] = json!("RawFileMemory");
    item.metadata["embedding"] = json!(vector);
    item.metadata["embedding_identity"] =
        identity.ok_or_else(|| invalid("raw file embedding identity missing"))?;
    item.metadata["summary_ids"] = json!(summaries.iter().map(|item| &item.id).collect::<Vec<_>>());
    item.metadata["tags"] = json!([
        "mode:fine",
        "multimodal:file",
        format!("chunk:{}/{}", index + 1, total)
    ]);
    let source = &mut item.metadata["sources"][0];
    source["chunk_index"] = json!(index);
    source["chunk_total"] = json!(total);
    source["content"] = json!(raw.memory);
    item.metadata
        .as_object_mut()
        .ok_or_else(|| invalid("raw file metadata must be an object"))?
        .remove("preceding_id");
    item.metadata
        .as_object_mut()
        .unwrap()
        .remove("following_id");
    Ok(item)
}
pub fn document_prompt(text: &str, context: &str, custom_tags: &[String]) -> String {
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/simple-reader-prompts.json"
    ))
    .expect("bundled reader prompts");
    let suffix = if crate::memos_scene::detect_lang(text) == "zh" {
        "_ZH"
    } else {
        ""
    };
    let tags = if custom_tags.is_empty() {
        String::new()
    } else {
        prompts[format!("CUSTOM_TAGS_INSTRUCTION{suffix}")]
            .as_str()
            .unwrap()
            .replace(
                "{custom_tags}",
                &serde_json::to_string(custom_tags).unwrap(),
            )
    };
    prompts[format!("SIMPLE_STRUCT_DOC_READER_PROMPT{suffix}")]
        .as_str()
        .unwrap()
        .replace("{context}", context)
        .replace("{chunk_text}", text)
        .replace("{custom_tags_prompt}", &tags)
}
pub fn transfer_document_chunk(
    raw: &TextualMemoryItem,
    reference_context: &str,
    custom_tags: &[String],
    context: Option<&UserContext>,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    struct DocumentProvider<'a> {
        provider: &'a dyn SideQueryProvider,
        prompt: String,
    }
    impl SideQueryProvider for DocumentProvider<'_> {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            let response = self.provider.query("", &self.prompt)?;
            let mut parsed = crate::memos_scene::try_parse_json_result(&response)
                .filter(|value| value.is_object())
                .ok_or_else(|| invalid("document reader returned invalid JSON"))?;
            if parsed.get("memory list").is_none() {
                if parsed["value"]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
                {
                    return Err(invalid("document reader returned no memory records"));
                }
                parsed = json!({"memory list":[parsed],"summary":""});
            }
            if parsed["memory list"]
                .as_array()
                .is_none_or(|items| items.is_empty())
            {
                return Err(invalid("document reader returned no memory records"));
            }
            Ok(parsed.to_string())
        }
    }
    let adapter = DocumentProvider {
        provider,
        prompt: document_prompt(&raw.memory, reference_context, custom_tags),
    };
    let mut items =
        transfer_chat_with_embedding(raw, custom_tags, context, false, &adapter, embed)?;
    for item in &mut items {
        item.metadata["memory_type"] = json!("LongTermMemory");
    }
    Ok(items)
}
pub fn chat_prompt(text: &str, custom_tags: &[String], remove_example: bool) -> String {
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/simple-reader-prompts.json"
    ))
    .expect("bundled reader prompts");
    let suffix = if crate::memos_scene::detect_lang(text) == "zh" {
        "_ZH"
    } else {
        ""
    };
    let mut prompt = prompts[format!("SIMPLE_STRUCT_MEM_READER_PROMPT{suffix}")]
        .as_str()
        .unwrap()
        .replace("${conversation}", text);
    let tags = if custom_tags.is_empty() {
        String::new()
    } else {
        prompts[format!("CUSTOM_TAGS_INSTRUCTION{suffix}")]
            .as_str()
            .unwrap()
            .replace(
                "{custom_tags}",
                &serde_json::to_string(custom_tags).expect("tags serialize"),
            )
    };
    prompt = prompt.replace("${custom_tags_prompt}", &tags);
    if remove_example {
        prompt = prompt.replace(
            prompts[format!("SIMPLE_STRUCT_MEM_READER_EXAMPLE{suffix}")]
                .as_str()
                .unwrap(),
            "",
        );
    }
    prompt
}
/// Transfer one raw chat memory. Request/embedding failures propagate. Upstream
/// invalid-JSON salvage remains visible in output metadata rather than silently
/// dropping the raw source on a successful cleanup.
pub fn transfer_chat(
    raw: &TextualMemoryItem,
    custom_tags: &[String],
    context: Option<&UserContext>,
    remove_example: bool,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    transfer_chat_with_embedding(
        raw,
        custom_tags,
        context,
        remove_example,
        provider,
        &|text| embed(text).map(|vector| (vector, None)),
    )
}
/// Provenance is supplied by the embedding executor, never by the model's
/// extracted memory JSON. It travels with each individual output vector.
pub fn transfer_chat_with_embedding(
    raw: &TextualMemoryItem,
    custom_tags: &[String],
    context: Option<&UserContext>,
    remove_example: bool,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    if !raw.metadata.is_object() {
        return Err(invalid("raw reader metadata must be an object"));
    }
    let response = provider.query("", &chat_prompt(&raw.memory, custom_tags, remove_example))?;
    let parsed = crate::memos_scene::try_parse_json_result(&response);
    let fallback = parsed
        .as_ref()
        .is_none_or(|value| value.as_object().is_none_or(|object| object.is_empty()));
    let value = if fallback {
        json!({"memory list":[{"key":raw.memory.chars().take(10).collect::<String>(),"memory_type":"UserMemory","value":raw.memory,"tags":[]}],"summary":raw.memory})
    } else {
        parsed.unwrap()
    };
    let list = value
        .get("memory list")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("reader response requires memory list"))?;
    let summary = value.get("summary").and_then(Value::as_str).unwrap_or("");
    let mut result = Vec::new();
    for entry in list {
        let entry = entry
            .as_object()
            .ok_or_else(|| invalid("reader memory must be an object"))?;
        let content = entry
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("reader memory value must be a string"))?;
        if content.trim().is_empty() {
            return Err(invalid("reader memory value is empty"));
        }
        let kind = entry
            .get("memory_type")
            .and_then(Value::as_str)
            .unwrap_or("LongTermMemory")
            .replace("长期记忆", "LongTermMemory")
            .replace("用户记忆", "UserMemory");
        let kind = if kind == "UserMemory" {
            "UserMemory"
        } else {
            "LongTermMemory"
        };
        let (vector, identity) = embed(content)?;
        if vector.is_empty() || vector.iter().any(|number| !number.is_finite()) {
            return Err(invalid("reader embedding must be nonempty and finite"));
        }
        let mut item = TextualMemoryItem::new(content);
        let metadata = item.metadata.as_object_mut().unwrap();
        let mut info = raw
            .metadata
            .get("info")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        info.remove("user_id");
        info.remove("session_id");
        metadata.insert("info".into(), json!(info));
        for field in ["user_id", "session_id", "mem_cube_id"] {
            if let Some(value) = raw.metadata.get(field) {
                metadata.insert(field.into(), value.clone());
            }
        }
        metadata.insert("memory_type".into(), json!(kind));
        metadata.insert("status".into(), json!("activated"));
        metadata.insert("type".into(), json!("fact"));
        metadata.insert("confidence".into(), json!(0.99));
        metadata.insert(
            "key".into(),
            entry
                .get("key")
                .filter(|value| value.is_string())
                .cloned()
                .unwrap_or(json!("")),
        );
        metadata.insert(
            "tags".into(),
            entry
                .get("tags")
                .filter(|value| value.is_array())
                .cloned()
                .unwrap_or(json!([])),
        );
        metadata.insert(
            "sources".into(),
            raw.metadata.get("sources").cloned().unwrap_or(json!([])),
        );
        metadata.insert("background".into(), json!(summary));
        metadata.insert("embedding".into(), json!(vector));
        metadata.insert("usage".into(), json!([]));
        if let Some(identity) = identity {
            if !identity.is_object()
                || identity["model"]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
                || identity["version"]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
            {
                return Err(invalid(
                    "reader embedding identity requires model and version",
                ));
            }
            metadata.insert("embedding_identity".into(), identity);
        }
        if fallback {
            metadata.insert("reader_parse_fallback".into(), json!(true));
        }
        if let Some(context) = context {
            if let Some(id) = &context.project_id {
                metadata.insert("project_id".into(), json!(id));
            }
            if let Some(id) = &context.manager_user_id {
                metadata.insert("manager_user_id".into(), json!(id));
            }
        }
        result.push(item);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedding_identity_is_per_item_executor_owned_and_validated() {
        let items=transfer_chat_with_embedding(&source(),&[],None,true,&Model(r#"{"memory list":[{"value":"tea","embedding_identity":{"model":"spoof"}},{"value":"coffee"}]}"#),&|text|Ok((vec![1.],Some(json!({"model":text,"version":"actual-v1"}))))).unwrap();
        assert_eq!(items[0].metadata["embedding_identity"]["model"], "tea");
        assert_eq!(items[1].metadata["embedding_identity"]["model"], "coffee");
        assert!(
            transfer_chat_with_embedding(
                &source(),
                &[],
                None,
                true,
                &Model(r#"{"memory list":[{"value":"tea"}]}"#),
                &|_| Ok((vec![1.], Some(json!({"model":"","version":"v1"}))))
            )
            .is_err()
        );
    }
    #[test]
    fn document_chunk_uses_reference_context_and_accepts_both_response_shapes() {
        struct Document(&'static str);
        impl SideQueryProvider for Document {
            fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
                assert!(prompt.contains("report-2026"));
                assert!(prompt.contains("The user likes tea"));
                assert!(!prompt.contains("{context}"));
                assert!(!prompt.contains("{chunk_text}"));
                Ok(self.0.into())
            }
        }
        for response in [
            r#"{"value":"tea fact","key":"tea","tags":["doc"]}"#,
            r#"{"memory list":[{"value":"tea fact","memory_type":"UserMemory"}],"summary":"tea summary"}"#,
        ] {
            let items = transfer_document_chunk(
                &source(),
                "report-2026",
                &[],
                None,
                &Document(response),
                &|_| Ok((vec![1.], None)),
            )
            .unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].memory, "tea fact");
            assert_eq!(items[0].metadata["memory_type"], "LongTermMemory");
            assert_eq!(items[0].metadata["user_id"], "alice");
        }
        assert!(
            transfer_document_chunk(
                &source(),
                "report-2026",
                &[],
                None,
                &Document("invalid"),
                &|_| Ok((vec![1.], None))
            )
            .is_err()
        );
        assert!(
            transfer_document_chunk(
                &source(),
                "report-2026",
                &[],
                None,
                &Document(r#"{"memory list":[]}"#),
                &|_| Ok((vec![1.], None))
            )
            .is_err()
        );
        assert!(document_prompt("中文文档", "参考", &["表格".into()]).contains("您是"));
    }
    struct Model(&'static str);
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(system.is_empty());
            assert!(prompt.contains("tea"));
            assert!(!prompt.contains("${conversation}"));
            Ok(self.0.into())
        }
    }
    fn source() -> TextualMemoryItem {
        let mut raw = TextualMemoryItem::new("The user likes tea");
        raw.metadata = json!({"user_id":"alice","session_id":"source-session","mem_cube_id":"cube","info":{"source":"chat","user_id":"spoofed"},"sources":[{"role":"user"}]});
        raw
    }
    #[test]
    fn simple_chat_transfer_preserves_source_context_and_normalizes_types() {
        let context: UserContext = serde_json::from_value(
            json!({"user_id":"foreign","project_id":"project","manager_user_id":"manager"}),
        )
        .unwrap();
        let items=transfer_chat(&source(),&["drink".into()],Some(&context),false,&Model(r#"{"memory list":[{"value":"User drinks tea","key":"tea","memory_type":"用户记忆","tags":["drink"]},{"value":"User likes green tea","memory_type":"other","tags":"bad"}],"summary":"tea summary"}"#),&|_|Ok(vec![1.0])).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].metadata["memory_type"], "UserMemory");
        assert_eq!(items[1].metadata["memory_type"], "LongTermMemory");
        assert_eq!(items[1].metadata["tags"], json!([]));
        assert_eq!(items[0].metadata["user_id"], "alice");
        assert_eq!(items[0].metadata["session_id"], "source-session");
        assert_eq!(items[0].metadata["project_id"], "project");
        assert_eq!(items[0].metadata["manager_user_id"], "manager");
        assert_eq!(items[0].metadata["sources"][0]["role"], "user");
        assert_eq!(items[0].metadata["info"]["source"], "chat");
        assert!(items[0].metadata["info"].get("user_id").is_none());
        assert_eq!(items[0].metadata["embedding"], json!([1.0]));
    }
    #[test]
    fn simple_chat_parse_salvage_is_visible_and_embedding_failure_propagates() {
        let items = transfer_chat(&source(), &[], None, true, &Model("bad JSON"), &|_| {
            Ok(vec![1.0])
        })
        .unwrap();
        assert_eq!(items[0].memory, source().memory);
        assert_eq!(items[0].metadata["reader_parse_fallback"], true);
        assert!(
            transfer_chat(
                &source(),
                &[],
                None,
                true,
                &Model(r#"{"memory list":[{"value":"tea"}]}"#),
                &|_| Ok(vec![f64::NAN])
            )
            .is_err()
        );
        assert!(
            transfer_chat(
                &source(),
                &[],
                None,
                true,
                &Model(r#"{"memory list":[{"value":17}]}"#),
                &|_| Ok(vec![1.0])
            )
            .is_err()
        );
        assert!(
            transfer_chat(
                &source(),
                &[],
                None,
                true,
                &Model(r#"{"summary":"tea"}"#),
                &|_| Ok(vec![1.0])
            )
            .is_err()
        );
    }
    #[test]
    fn simple_chat_prompt_uses_language_tags_and_example_switch() {
        let full = chat_prompt("tea", &["drink".into()], false);
        let shorter = chat_prompt("tea", &["drink".into()], true);
        let prompts: Value = serde_json::from_str(include_str!(
            "../third_party/memos/simple-reader-prompts.json"
        ))
        .unwrap();
        assert!(full.contains("drink"));
        assert_eq!(
            shorter,
            full.replace(
                prompts["SIMPLE_STRUCT_MEM_READER_EXAMPLE"]
                    .as_str()
                    .unwrap(),
                ""
            )
        );
        let chinese = chat_prompt("用户喜欢喝茶", &["饮品".into()], true);
        assert!(chinese.contains("您是记忆提取专家"));
        assert!(chinese.contains("饮品"));
        assert!(!chinese.contains("${custom_tags_prompt}"));
    }
}
