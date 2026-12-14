//! Native multimodal StringParser fast-mode document extraction.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
pub fn source(text: &str) -> Value {
    json!({"type":"doc","content":text,"lang":crate::memos_scene::detect_lang(text)})
}
pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    splitters: &crate::memos_chunker::DocumentTextSplitters,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    parse_fast_with_embedding(message, info, context, splitters, true, embed)
}
pub fn parse_fast_with_embedding(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    splitters: &crate::memos_chunker::DocumentTextSplitters,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let Some(text) = message.as_str() else {
        return Ok(Vec::new());
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for chunk in splitters.chunk(text, false) {
        if chunk.trim().is_empty() {
            continue;
        }
        let mut parsed = crate::memos_text_content::parse_fast_with_embedding(
            &json!({"type":"text","text":chunk}),
            info,
            context,
            need_embedding,
            embed,
        )?;
        for item in &mut parsed {
            item.metadata["sources"] = json!([source(&chunk)]);
        }
        items.extend(parsed);
    }
    Ok(items)
}
pub fn parse_fine() -> Vec<TextualMemoryItem> {
    Vec::new()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_use_actual_embeddings_and_doc_sources() {
        let splitters = crate::memos_chunker::DocumentTextSplitters::from_environment(
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        let items = parse_fast(
            &json!("  用户喜欢茶。  "),
            &json!({"user_id":"alice","session_id":"session"}),
            None,
            &splitters,
            &|texts| {
                assert_eq!(texts, &["用户喜欢茶。".to_owned()]);
                Ok(vec![vec![1., 0.]])
            },
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].metadata["sources"][0]["type"], "doc");
        assert_eq!(items[0].metadata["sources"][0]["content"], "用户喜欢茶。");
        assert_eq!(items[0].metadata["user_id"], "alice");
        assert_eq!(items[0].metadata["embedding"], json!([1., 0.]));
        assert!(parse_fine().is_empty());
    }
    #[test]
    fn invalid_input_skips_io_and_failed_embeddings_propagate() {
        let splitters = crate::memos_chunker::DocumentTextSplitters::from_environment(
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        for value in [json!(" "), json!({"text":"not string"})] {
            assert!(
                parse_fast(&value, &json!({}), None, &splitters, &|_| panic!())
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            parse_fast(&json!("text"), &json!({}), None, &splitters, &|_| Err(
                "embedding failed".into()
            ))
            .is_err()
        );
    }
}
