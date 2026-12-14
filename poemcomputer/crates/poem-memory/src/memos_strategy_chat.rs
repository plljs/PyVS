//! Native StrategyStruct scene grouping and upstream strategy prompts.
use crate::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
};
use poem_config::memos_reader_config::StrategyChatChunker;
use serde_json::Value;
/// The strategy stage precedes the inherited o200k token windows. It does not
/// apply SimpleStruct's role filtering or fixed ten-message scene groups.
pub fn scene_groups(
    scenes: &Value,
    config: &StrategyChatChunker,
) -> Result<Vec<Vec<Value>>, String> {
    let scenes = scenes
        .as_array()
        .ok_or("normalized strategy scenes must be an array")?;
    let mut groups = Vec::<Vec<Value>>::new();
    for scene in scenes {
        let items = scene
            .as_array()
            .ok_or("strategy chat scenes must contain message arrays")?;
        // The inherited window iterator requires dict messages and text content.
        for item in items {
            if !item.is_object() || !item["content"].is_string() {
                return Err("strategy chat messages must be objects with text content".into());
            }
        }
        match config {
            StrategyChatChunker::ContentLength { maximum } => {
                if items.is_empty() {
                    continue;
                }
                let mut group = Vec::new();
                let mut length = 0i64;
                for item in items {
                    let size = i64::try_from(item["content"].as_str().unwrap().chars().count())
                        .map_err(|_| "strategy content length overflow")?;
                    if group.is_empty()
                        || length
                            .checked_add(size)
                            .ok_or("strategy content length overflow")?
                            <= *maximum
                    {
                        group.push(item.clone());
                        length = length
                            .checked_add(size)
                            .ok_or("strategy content length overflow")?;
                    } else {
                        let last = group.last().unwrap().clone();
                        let previous =
                            i64::try_from(last["content"].as_str().unwrap().chars().count())
                                .map_err(|_| "strategy content length overflow")?;
                        groups.push(group);
                        group = vec![last, item.clone()];
                        length = previous
                            .checked_add(size)
                            .ok_or("strategy content length overflow")?;
                    }
                }
                groups.push(group);
            }
            StrategyChatChunker::Session { size, overlap } => {
                if *size == 0 || *overlap >= *size {
                    return Err("strategy session size must exceed overlap".into());
                }
                if items.len() <= *overlap {
                    groups.push(items.clone());
                } else {
                    for start in (0..items.len() - overlap).step_by(size - overlap) {
                        groups.push(
                            items[start..start.saturating_add(*size).min(items.len())].to_vec(),
                        );
                    }
                }
            }
        }
    }
    Ok(groups)
}
pub fn chat_prompt(text: &str, tags: &[String]) -> String {
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/strategy-reader-prompts.json"
    ))
    .expect("bundled strategy prompts");
    let common: Value = serde_json::from_str(include_str!(
        "../third_party/memos/simple-reader-prompts.json"
    ))
    .expect("bundled tags prompts");
    let suffix = if crate::memos_scene::detect_lang(text) == "zh" {
        "_ZH"
    } else {
        ""
    };
    let tags = if tags.is_empty() {
        String::new()
    } else {
        common[format!("CUSTOM_TAGS_INSTRUCTION{suffix}")]
            .as_str()
            .unwrap()
            .replace("{custom_tags}", &serde_json::to_string(tags).unwrap())
    };
    prompts[format!("STRATEGY_STRUCT_MEM_READER_PROMPT{suffix}")]
        .as_str()
        .unwrap()
        .replace("${conversation}", text)
        .replace("${custom_tags_prompt}", &tags)
}
/// Supply the strategy prompt to the same validated extraction/vector pipeline.
/// Fixes upstream's missing self.parse_json_result rather than silently salvaging
/// every successful generation as unextracted original text.
pub fn transfer_chat_with_embedding(
    raw: &TextualMemoryItem,
    tags: &[String],
    context: Option<&UserContext>,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    struct StrategyProvider<'a> {
        provider: &'a dyn SideQueryProvider,
        prompt: String,
    }
    impl SideQueryProvider for StrategyProvider<'_> {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            self.provider.query("", &self.prompt)
        }
    }
    crate::memos_simple_transfer::transfer_chat_with_embedding(
        raw,
        tags,
        context,
        false,
        &StrategyProvider {
            provider,
            prompt: chat_prompt(&raw.memory, tags),
        },
        embed,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn upstream_strategy_ast_fixtures() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos_strategy_chat/upstream.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let config = if case["config"]["chunk_type"] == "content_length" {
                StrategyChatChunker::ContentLength {
                    maximum: case["config"]["chunk_length"].as_i64().unwrap(),
                }
            } else {
                StrategyChatChunker::Session {
                    size: case["config"]["chunk_session"].as_u64().unwrap() as usize,
                    overlap: case["config"]["chunk_overlap"].as_u64().unwrap() as usize,
                }
            };
            assert_eq!(
                json!(scene_groups(&case["scenes"], &config).unwrap()),
                case["groups"]
            );
        }
    }
    #[test]
    fn strategy_prompt_does_not_use_simple_examples() {
        let english = chat_prompt("user: I prefer tea", &["drink".into()]);
        assert!(english.contains("Strict attribution"));
        assert!(english.contains("user: I prefer tea"));
        assert!(english.contains("drink"));
        assert!(!english.contains("${conversation}"));
        let chinese = chat_prompt("用户喜欢喝茶，每天早晨喝绿茶。", &[]);
        assert!(chinese.contains("您是记忆提取专家"));
    }
}
