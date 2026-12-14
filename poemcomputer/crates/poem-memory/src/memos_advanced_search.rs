//! AdvancedSearcher staged retrieval, sufficiency judgement and memory recreation.
use crate::{memos::TextualMemoryItem, memos_search_paths::PathOptions};
use serde_json::{Map, Value, json};
pub trait AdvancedBackend {
    fn retrieve(&self, query: &str, top_k: usize) -> Result<Vec<(TextualMemoryItem, f64)>, String>;
    fn generate(&self, prompt: &str) -> Result<String, String>;
    fn retry_delay(&self) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
pub fn parse_structured_output(content: &str) -> Result<Map<String, Value>, String> {
    let pattern = fancy_regex::Regex::new(r"(?s)<([a-zA-Z_][a-zA-Z0-9_]*)>(.*?)</\1>").unwrap();
    let mut result = Map::new();
    for captures in pattern.captures_iter(content) {
        let captures = captures.map_err(|_| "structured response regex limit exceeded")?;
        let text = captures[2].trim();
        let lines = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        let value = if !lines.is_empty() && lines.iter().all(|line| line.starts_with('-')) {
            json!(
                lines
                    .iter()
                    .map(|line| line[1..].trim())
                    .collect::<Vec<_>>()
            )
        } else {
            json!(text)
        };
        result.insert(captures[1].into(), value);
    }
    Ok(result)
}
pub fn build_prompt(
    name: &str,
    query: &str,
    memories: &str,
    previous: &[String],
    top_k: usize,
) -> Result<String, String> {
    let templates: Value = serde_json::from_str(include_str!("data/memos-advanced-prompts.json"))
        .expect("embedded advanced templates");
    let template = templates[name]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or("advanced prompt not found")?;
    let phrases = if previous.is_empty() {
        String::new()
    } else {
        format!("- {}", previous.join("\n- "))
    };
    let quota = top_k.to_string();
    let pattern =
        regex::Regex::new(r"\{\{|\}\}|\{(query|memories|previous_retrieval_phrases|top_k)\}")
            .unwrap();
    Ok(pattern
        .replace_all(template, |capture: &regex::Captures<'_>| {
            match capture.get(1).map(|m| m.as_str()) {
                Some("query") => query,
                Some("memories") => memories,
                Some("previous_retrieval_phrases") => &phrases,
                Some("top_k") => &quota,
                _ => {
                    if &capture[0] == "{{" {
                        "{"
                    } else {
                        "}"
                    }
                }
            }
        })
        .into_owned())
}
fn model_output(
    backend: &dyn AdvancedBackend,
    prompt: &str,
    attempts: usize,
) -> Result<Map<String, Value>, String> {
    let mut error = String::new();
    for attempt in 0..attempts {
        match backend
            .generate(prompt)
            .and_then(|text| parse_structured_output(&text))
        {
            Ok(value) => return Ok(value),
            Err(reason) => error = reason,
        }
        if attempt + 1 < attempts {
            backend.retry_delay();
        }
    }
    Err(error)
}
fn unique_text(items: &[TextualMemoryItem]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .iter()
        .filter(|item| seen.insert(item.memory.clone()))
        .map(|item| item.memory.clone())
        .collect()
}
fn finish(
    original: &[TextualMemoryItem],
    text: &[String],
    rewritten: bool,
    user: &Value,
    top_k: usize,
) -> Vec<TextualMemoryItem> {
    if !rewritten {
        return original.iter().take(top_k).cloned().collect();
    }
    text.iter()
        .take(top_k)
        .map(|text| {
            let mut item = TextualMemoryItem::new(text);
            item.metadata["user_id"] = user.clone();
            item
        })
        .collect()
}
pub fn deep_search(
    backend: &dyn AdvancedBackend,
    query: &str,
    top_k: usize,
) -> Result<Vec<TextualMemoryItem>, String> {
    let base = backend.retrieve(query, top_k)?;
    let original = crate::memos_search_finalize::finalize(
        base.clone(),
        &PathOptions {
            top_k,
            ..Default::default()
        },
        true,
        false,
    )?;
    if original.is_empty() {
        return Ok(original);
    }
    let user = original[0]
        .metadata
        .get("user_id")
        .cloned()
        .unwrap_or(Value::Null);
    let mut text = unique_text(&original);
    let mut previous = vec![query.into()];
    let mut rewritten = false;
    for stage in 0..=3 {
        let action = (|| -> Result<Option<Vec<TextualMemoryItem>>, String> {
            let listing = format!("- {}\n", text.join("\n- "));
            if stage == 3 {
                let prompt = build_prompt("memory_judgement", query, &listing, &[], top_k)?;
                let mut successful = false;
                for attempt in 0..3 {
                    match model_output(backend, &prompt, 1) {
                        Ok(value)
                            if value.contains_key("reason") && value.contains_key("can_answer") =>
                        {
                            successful = true;
                            break;
                        }
                        _ => {
                            if attempt < 2 {
                                backend.retry_delay();
                            }
                        }
                    }
                }
                if !successful {
                    return Err("advanced judgement failed".into());
                }
                return Ok(Some(finish(&original, &text, rewritten, &user, top_k)));
            }
            let prompt = build_prompt(
                &format!("stage{}_expand_retrieve", stage + 1),
                query,
                &listing,
                &previous,
                top_k,
            )?;
            let result = model_output(backend, &prompt, 3)?;
            let answer = result
                .get("can_answer")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            if matches!(answer.as_str(), "true" | "yes" | "y" | "1") {
                return Ok(Some(finish(&original, &text, rewritten, &user, top_k)));
            }
            let phrases = result
                .get("retrieval_phrases")
                .or_else(|| result.get("retrival_phrases"));
            let phrases = match phrases {
                Some(Value::Array(phrases)) => phrases
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string())
                    })
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>(),
                Some(Value::String(text)) => text
                    .lines()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .collect(),
                _ => vec![],
            };
            previous.extend(phrases.iter().cloned());
            let mut merged = base.clone();
            for phrase in phrases {
                merged.extend(backend.retrieve(&phrase, 3)?);
            }
            let items = crate::memos_search_finalize::finalize(
                merged,
                &PathOptions {
                    top_k: top_k.checked_mul(2).ok_or("advanced quota overflow")?,
                    ..Default::default()
                },
                true,
                false,
            )?;
            rewritten = true;
            text = unique_text(&items);
            let listing = text
                .iter()
                .enumerate()
                .map(|(i, text)| format!("- [{i}] {text}"))
                .collect::<Vec<_>>()
                .join("\n");
            let prompt = build_prompt("memory_recreate_enhancement", query, &listing, &[], top_k)?;
            let mut enhanced = None;
            for _ in 0..4 {
                match model_output(backend, &prompt, 1) {
                    Ok(result) => {
                        if let Some(Value::Array(answer)) = result.get("answer") {
                            let answer = answer
                                .iter()
                                .map(|v| {
                                    v.as_str()
                                        .map(str::to_owned)
                                        .ok_or("advanced answer must contain text")
                                })
                                .collect::<Result<Vec<_>, _>>()?;
                            enhanced = Some(answer);
                            break;
                        }
                    }
                    Err(_) => {}
                }
                backend.retry_delay();
            }
            text = enhanced.ok_or("advanced enhancement failed")?;
            Ok(None)
        })();
        match action {
            Ok(Some(items)) => return Ok(items),
            Ok(None) | Err(_) => continue,
        }
    }
    Ok(original)
}
