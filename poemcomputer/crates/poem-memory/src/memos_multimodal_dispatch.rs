//! Native multimodal parser classification and persisted-source reconstruction.
use serde_json::{Value, json};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParserKind {
    String,
    Text,
    File,
    Image,
    User,
    Assistant,
    System,
    Tool,
}
pub fn classify(message: &Value) -> Option<ParserKind> {
    if message.is_string() {
        return Some(ParserKind::String);
    }
    if !message.is_object() {
        return None;
    }
    match message["type"].as_str() {
        Some("text") => return Some(ParserKind::Text),
        Some("file") => return Some(ParserKind::File),
        Some("image_url") => return Some(ParserKind::Image),
        _ => {}
    }
    role(&message["role"])
}
fn role(value: &Value) -> Option<ParserKind> {
    match value.as_str() {
        Some("user") => Some(ParserKind::User),
        Some("assistant") => Some(ParserKind::Assistant),
        Some("system") => Some(ParserKind::System),
        Some("tool") => Some(ParserKind::Tool),
        _ => None,
    }
}
pub fn classify_source(source: &Value) -> Option<ParserKind> {
    match source["type"].as_str() {
        Some("file") => Some(ParserKind::File),
        Some("text") => Some(ParserKind::Text),
        Some("image" | "image_url") => Some(ParserKind::Image),
        _ => role(&source["role"]),
    }
}
pub fn rebuild(source: &Value) -> Result<Value, String> {
    if let Some(part) = source.get("content_part") {
        if !part.is_object() || part["type"].as_str() != source["type"].as_str() {
            return Err("multimodal source part type mismatch".into());
        }
        return Ok(part.clone());
    }
    if source["type"] == "input_audio" {
        return Ok(
            json!({"type":"input_audio","input_audio":{"data":source["content"].as_str().ok_or("audio source data missing")?,"format":source["format"].as_str().unwrap_or("wav")}}),
        );
    }
    match classify_source(source).ok_or("unsupported multimodal source type or role")? {
        ParserKind::File => crate::memos_file_source::rebuild_from_source(source),
        ParserKind::Image => crate::memos_image_reader::rebuild_from_source(source),
        ParserKind::Text => Ok(
            json!({"type":"text","text":source.get("content").cloned().unwrap_or_else(||json!(""))}),
        ),
        ParserKind::System => Ok(crate::memos_system_parser::rebuild_from_source(source)),
        ParserKind::User | ParserKind::Assistant | ParserKind::Tool => {
            let mut message = json!({"role":source["role"],"content":source.get("content").cloned().unwrap_or(Value::Null)});
            for field in ["name", "tool_call_id", "tool_calls"] {
                if let Some(value) = source.get(field) {
                    message[field] = value.clone();
                }
            }
            Ok(message)
        }
        ParserKind::String => Err("string source reconstruction requires document dispatch".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_content_kind_precedes_role_and_unknown_kind_falls_back() {
        assert_eq!(
            classify(&json!({"type":"text","role":"user","text":"hi"})),
            Some(ParserKind::Text)
        );
        assert_eq!(
            classify(&json!({"type":"unknown","role":"assistant"})),
            Some(ParserKind::Assistant)
        );
        assert_eq!(classify(&json!("document")), Some(ParserKind::String));
        assert_eq!(classify(&json!(7)), None);
        assert_eq!(
            classify_source(&json!({"type":"image_url","role":"user"})),
            Some(ParserKind::Image)
        );
    }
    #[test]
    fn reconstruction_preserves_ids_content_and_fails_unknown_sources() {
        let source = json!({"type":"chat","role":"tool","content":"result","tool_call_id":"call1","name":"read"});
        assert_eq!(
            rebuild(&source).unwrap(),
            json!({"role":"tool","content":"result","tool_call_id":"call1","name":"read"})
        );
        assert_eq!(
            rebuild(&json!({"type":"text","content":"原文"})).unwrap(),
            json!({"type":"text","text":"原文"})
        );
        assert!(rebuild(&json!({"type":"unknown"})).is_err());
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseMode {
    Fast,
    Fine,
}
pub trait ParserServices {
    /// MultiModalStruct parses leaves without vectors, then embeds windows.
    fn need_embedding(&self) -> bool {
        true
    }
    fn splitters(&self) -> &crate::memos_chunker::DocumentTextSplitters;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String>;
    /// Role/image parsing owns real model analysis; no placeholder success is allowed.
    fn parse_special(
        &self,
        kind: ParserKind,
        message: &Value,
        info: &Value,
        mode: ParseMode,
    ) -> Result<Vec<crate::memos::TextualMemoryItem>, String>;
}
pub fn parse(
    message: &Value,
    info: &Value,
    context: Option<&crate::memos_scheduler::UserContext>,
    mode: ParseMode,
    services: &dyn ParserServices,
) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
    parse_nested(message, info, context, mode, services, 0)
}
fn parse_nested(
    message: &Value,
    info: &Value,
    context: Option<&crate::memos_scheduler::UserContext>,
    mode: ParseMode,
    services: &dyn ParserServices,
    depth: usize,
) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
    if depth > 64 {
        return Err("multimodal message nesting exceeds limit".into());
    }
    if let Some(messages) = message.as_array() {
        let mut output = Vec::new();
        for message in messages {
            output.extend(parse_nested(
                message,
                info,
                context,
                mode,
                services,
                depth + 1,
            )?);
        }
        return Ok(output);
    }
    let Some(kind) = classify(message) else {
        return Ok(Vec::new());
    };
    let embed = |texts: &[String]| services.embed(texts);
    match (kind, mode) {
        (ParserKind::System, ParseMode::Fast) => {
            crate::memos_system_parser::preprocess_fast(message)?;
            Ok(crate::memos_system_parser::parse_fast())
        }
        (ParserKind::System, ParseMode::Fine) => {
            crate::memos_system_parser::parse_fine(message, info, context, &embed)
        }
        (ParserKind::Tool, ParseMode::Fast) => {
            crate::memos_tool_parser::parse_fast(message, info, context, services.splitters())
        }
        (ParserKind::Assistant, ParseMode::Fast) => crate::memos_assistant_parser::parse_fast(
            message,
            info,
            context,
            services.need_embedding(),
            &embed,
        ),
        (ParserKind::User, ParseMode::Fast) => crate::memos_user_parser::parse_fast(
            message,
            info,
            context,
            services.need_embedding(),
            &embed,
        ),
        (ParserKind::String, ParseMode::Fast) => {
            crate::memos_string_parser::parse_fast_with_embedding(
                message,
                info,
                context,
                services.splitters(),
                services.need_embedding(),
                &embed,
            )
        }
        (ParserKind::Text, ParseMode::Fast) => {
            crate::memos_text_content::parse_fast_with_embedding(
                message,
                info,
                context,
                services.need_embedding(),
                &embed,
            )
        }
        (ParserKind::File, ParseMode::Fast) => crate::memos_file_fast::parse_fast_with_embedding(
            message,
            info,
            context,
            &|text| Ok(services.splitters().chunk(text, false)),
            services.need_embedding(),
            &embed,
        ),
        (
            ParserKind::String
            | ParserKind::Text
            | ParserKind::User
            | ParserKind::Assistant
            | ParserKind::Tool,
            ParseMode::Fine,
        ) => Ok(Vec::new()),
        _ => services.parse_special(kind, message, info, mode),
    }
}
pub fn parse_batch(
    messages: &[Value],
    info: &Value,
    context: Option<&crate::memos_scheduler::UserContext>,
    mode: ParseMode,
    services: &dyn ParserServices,
) -> Result<Vec<Vec<crate::memos::TextualMemoryItem>>, String> {
    messages
        .iter()
        .map(|message| parse(message, info, context, mode, services))
        .collect()
}
#[cfg(test)]
mod parse_tests {
    use super::*;
    struct Services(crate::memos_chunker::DocumentTextSplitters);
    impl ParserServices for Services {
        fn splitters(&self) -> &crate::memos_chunker::DocumentTextSplitters {
            &self.0
        }
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
            if texts.iter().any(|text| text == "fail") {
                return Err("embedding failed".into());
            }
            Ok(texts.iter().map(|_| vec![1., 0.]).collect())
        }
        fn parse_special(
            &self,
            _: ParserKind,
            _: &Value,
            _: &Value,
            _: ParseMode,
        ) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
            Err("special parser not bound".into())
        }
    }
    #[test]
    fn mixed_nested_and_batch_inputs_preserve_order_and_boundaries() {
        let services = Services(
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap(),
        );
        let messages = vec![
            json!(["first",[{"type":"text","text":"second"}]]),
            json!({"type":"file","file":{"file_data":"third"}}),
            json!(7),
        ];
        let batches = parse_batch(
            &messages,
            &json!({"user_id":"alice"}),
            None,
            ParseMode::Fast,
            &services,
        )
        .unwrap();
        assert_eq!(
            batches.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![2, 1, 0]
        );
        assert_eq!(batches[0][0].memory, "first");
        assert_eq!(batches[0][1].memory, "second");
        assert_eq!(batches[1][0].memory, "third");
        assert!(
            parse(
                &json!(["first",{"type":"text","text":"fail"}]),
                &json!({}),
                None,
                ParseMode::Fast,
                &services
            )
            .is_err()
        );
        assert!(
            parse(
                &json!({"type":"image_url","image_url":"https://example.com/image"}),
                &json!({}),
                None,
                ParseMode::Fast,
                &services
            )
            .is_err()
        );
        assert!(
            parse(
                &json!(["text",{"type":"text","text":"hello"}]),
                &json!({}),
                None,
                ParseMode::Fine,
                &services
            )
            .unwrap()
            .is_empty()
        );
    }
}
#[cfg(test)]
mod role_lifecycle_tests {
    use super::*;
    struct Services(crate::memos_chunker::DocumentTextSplitters);
    impl ParserServices for Services {
        fn splitters(&self) -> &crate::memos_chunker::DocumentTextSplitters {
            &self.0
        }
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
            Ok(texts.iter().map(|_| vec![1., 0.]).collect())
        }
        fn parse_special(
            &self,
            _: ParserKind,
            _: &Value,
            _: &Value,
            _: ParseMode,
        ) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
            panic!("implemented roles must not route to special handler")
        }
    }
    #[test]
    fn system_source_reconstruction_and_fast_preprocessing_use_native_parser() {
        let message = json!({"role":"system","content":"prefix<tool_schema>[{'name':'read'}]</tool_schema>suffix","chat_time":"now","message_id":"s1"});
        let source = crate::memos_system_parser::create_source(&message, &json!({})).unwrap();
        let rebuilt = rebuild(&source).unwrap();
        assert_eq!(
            rebuilt,
            json!({"role":"system","content":"[{'name':'read'}]","chat_time":"now","message_id":"s1"})
        );
        let services = Services(
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap(),
        );
        assert!(
            parse(&message, &json!({}), None, ParseMode::Fast, &services)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse(
                &json!({"role":"system","content":42}),
                &json!({}),
                None,
                ParseMode::Fast,
                &services
            )
            .is_err()
        );
    }
    #[test]
    fn fast_role_batch_and_fine_leaf_modes_do_not_duplicate_memories() {
        let services = Services(
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap(),
        );
        let messages = vec![
            json!({"role":"system","content":"system instructions"}),
            json!({"role":"user","content":"request","message_id":"u1"}),
            json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","function":{"name":"read","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"c1","content":"result"}),
        ];
        let result = parse_batch(
            &messages,
            &json!({"user_id":"alice"}),
            None,
            ParseMode::Fast,
            &services,
        )
        .unwrap();
        assert_eq!(
            result.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![0, 1, 1, 1]
        );
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-tree-metadata-defaults.json"
        ))
        .unwrap();
        for item in result.iter().flatten() {
            for key in fixture["defaults"].as_object().unwrap().keys() {
                assert!(item.metadata.get(key).is_some(), "missing {key}");
            }
            assert_eq!(item.metadata["version"], 1);
            assert!(item.metadata["created_at"].is_string());
        }
        assert_eq!(result[1][0].metadata["memory_type"], "UserMemory");
        assert_eq!(
            result[2][0].metadata["sources"][0]["tool_calls"][0]["id"],
            "c1"
        );
        assert_eq!(result[3][0].metadata["sources"][0]["tool_call_id"], "c1");
        assert!(
            parse_batch(&messages[1..], &json!({}), None, ParseMode::Fine, &services)
                .unwrap()
                .iter()
                .all(Vec::is_empty)
        );
        let schema = json!({"role":"system","content":"[{\"name\":\"read\",\"parameters\":{}}]"});
        let result = parse(&schema, &json!({}), None, ParseMode::Fine, &services).unwrap();
        assert_eq!(result[0].metadata["memory_type"], "ToolSchemaMemory");
        for key in fixture["defaults"].as_object().unwrap().keys() {
            assert!(
                result[0].metadata.get(key).is_some(),
                "schema missing {key}"
            );
        }
    }
}
#[cfg(test)]
mod media_roundtrip_tests {
    use super::*;
    #[test]
    fn user_audio_source_retains_payload_and_tool_audio_rebuilds_exactly() {
        let part = json!({"type":"input_audio","input_audio":{"data":"original-base64","format":"mp3"},"custom":{"id":"a1"}});
        let source = crate::memos_user_parser::sources(
            &json!({"role":"user","message_id":"m1","content":[part.clone()]}),
        )
        .unwrap();
        assert_eq!(source[0]["message_id"], "m1");
        assert_eq!(rebuild(&source[0]).unwrap(), part);
        let source = json!({"type":"input_audio","role":"tool","tool_call_id":"c1","content":"original-base64","format":"wav"});
        assert_eq!(
            rebuild(&source).unwrap(),
            json!({"type":"input_audio","input_audio":{"data":"original-base64","format":"wav"}})
        );
        assert!(rebuild(&json!({"type":"input_audio","content_part":{"type":"file"}})).is_err());
    }
}

#[cfg(test)]
mod deferred_embedding_tests {
    use super::*;
    struct Services(crate::memos_chunker::DocumentTextSplitters);
    impl ParserServices for Services {
        fn need_embedding(&self) -> bool {
            false
        }
        fn splitters(&self) -> &crate::memos_chunker::DocumentTextSplitters {
            &self.0
        }
        fn embed(&self, _: &[String]) -> Result<Vec<Vec<f64>>, String> {
            panic!("leaf parsing must defer network embedding until aggregation")
        }
        fn parse_special(
            &self,
            _: ParserKind,
            _: &Value,
            _: &Value,
            _: ParseMode,
        ) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
            panic!("not a special parser")
        }
    }
    #[test]
    fn every_textual_leaf_defers_embedding_and_retains_source() {
        let services = Services(
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap(),
        );
        for (message, kind) in [
            (json!("document"), "doc"),
            (json!({"type":"text","text":"text"}), "text"),
            (
                json!({"type":"file","file":{"file_data":"payload"}}),
                "file",
            ),
            (json!({"role":"user","content":"user"}), "chat"),
            (json!({"role":"assistant","content":"assistant"}), "chat"),
        ] {
            let items = parse(
                &message,
                &json!({"user_id":"u","session_id":"s"}),
                None,
                ParseMode::Fast,
                &services,
            )
            .unwrap();
            assert_eq!(items.len(), 1);
            assert!(items[0].metadata["embedding"].is_null());
            assert_eq!(items[0].metadata["sources"][0]["type"], kind);
            assert_eq!(items[0].metadata["user_id"], "u");
        }
    }
}
