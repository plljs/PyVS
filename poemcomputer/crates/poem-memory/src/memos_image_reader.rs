//! Native ImageParser request and result normalization.
use serde_json::{Value, json};
pub fn parse_fast(
    message: &Value,
    info: &Value,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<crate::memos::TextualMemoryItem, String> {
    let source = source(message)?;
    let url = source["url"].as_str().ok_or("image source URL missing")?;
    let content = if url.starts_with("data:image/") {
        "[image_url]: [inline image data]".into()
    } else {
        format!("[image_url]: {url}")
    };
    let mut info = info
        .as_object()
        .cloned()
        .ok_or("image reader info must be an object")?;
    let user = info.remove("user_id").unwrap_or_else(|| json!(""));
    let session = info.remove("session_id").unwrap_or_else(|| json!(""));
    let vector = if need_embedding {
        let vectors = embed(std::slice::from_ref(&content))?;
        if vectors.len() != 1 || vectors[0].is_empty() || vectors[0].iter().any(|n| !n.is_finite())
        {
            return Err("invalid image reference embedding".into());
        }
        json!(vectors[0])
    } else {
        Value::Null
    };
    let key = content
        .trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned();
    let mut item = crate::memos::TextualMemoryItem::new(&content);
    item.metadata = json!({"user_id":user,"session_id":session,"memory_type":"UserMemory","status":"activated","tags":["mode:fast","multimodal:image"],"key":key,"embedding":vector,"usage":[],"sources":[source],"background":"","confidence":0.99,"type":"fact","info":info});
    Ok(item)
}
pub fn validate_data_url(url: &str) -> Result<(), String> {
    use base64::Engine;
    const LIMIT: usize = 10 * 1024 * 1024;
    if url.len() > LIMIT.div_ceil(3) * 4 + 128 {
        return Err("image payload exceeds 10 MiB".into());
    }
    let (header, encoded) = url.split_once(',').ok_or("invalid image data URL")?;
    let mime = header
        .strip_prefix("data:")
        .and_then(|header| header.strip_suffix(";base64"))
        .ok_or("image data URL requires base64 encoding")?;
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err("unsupported image data URL format".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "invalid image base64")?;
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err("image payload is empty or exceeds 10 MiB".into());
    }
    let matches = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !matches {
        return Err("image payload signature does not match MIME type".into());
    }
    Ok(())
}
pub fn source(message: &Value) -> Result<Value, String> {
    let image = message
        .get("image_url")
        .ok_or("image message requires image_url")?;
    let (url, detail) = if image.is_object() {
        (
            image["url"].as_str().ok_or("image URL must be text")?,
            image["detail"].as_str().unwrap_or("auto"),
        )
    } else {
        (image.as_str().ok_or("image URL must be text")?, "auto")
    };
    if url.is_empty() {
        return Err("image URL is empty".into());
    }
    if !matches!(detail, "auto" | "low" | "high") {
        return Err("invalid image detail".into());
    }
    Ok(
        json!({"type":"image","content":url,"url":url,"detail":detail,"image_info":if image.is_object(){image.clone()}else{json!({})}}),
    )
}
pub fn rebuild_from_source(source: &Value) -> Result<Value, String> {
    let url = ["url", "image_path", "content"]
        .into_iter()
        .filter_map(|key| source[key].as_str())
        .find(|value| !value.is_empty())
        .ok_or("image source URL missing")?
        .replace("[image_url]: ", "");
    let detail = source["detail"].as_str().unwrap_or("auto");
    let message = json!({"type":"image_url","image_url":{"url":url,"detail":detail,"image_id":source["image_info"]["image_id"].as_str().unwrap_or("")}});
    self::source(&message)?;
    Ok(message)
}
pub fn messages(
    message: &Value,
    context: &[String],
    language: Option<&str>,
) -> Result<Value, String> {
    let source = source(message)?;
    let language = context
        .iter()
        .find(|text| !text.is_empty())
        .map(|text| crate::memos_scene::detect_lang(text))
        .or(language)
        .unwrap_or("en");
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/image-reader-prompts.json"
    ))
    .expect("bundled image prompts");
    let prompt = prompts[if language == "zh" {
        "IMAGE_ANALYSIS_PROMPT_ZH"
    } else {
        "IMAGE_ANALYSIS_PROMPT_EN"
    }]
    .as_str()
    .unwrap()
    .replace(
        "{context}",
        context
            .iter()
            .filter(|text| !text.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .trim(),
    );
    Ok(
        json!([{"role":"user","content":[{"type":"text","text":prompt},{"type":"image_url","image_url":{"url":source["url"],"detail":source["detail"]}}]}]),
    )
}
pub fn parse_analysis(response: &str) -> Result<Value, String> {
    let mut parsed = crate::memos_scene::try_parse_json_result(response)
        .filter(Value::is_object)
        .ok_or("image analyzer returned invalid JSON")?;
    if parsed["memory list"]
        .as_array()
        .is_none_or(|items| items.is_empty())
    {
        let summary = parsed["summary"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or("image analyzer returned no extracted content")?
            .to_string();
        parsed["memory list"] =
            json!([{"value":summary,"memory_type":"LongTermMemory","tags":["image","visual"]}]);
    }
    let list = parsed["memory list"]
        .as_array_mut()
        .ok_or("image memory list must be an array")?;
    for item in list {
        let value = item["value"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or("image memory value missing")?
            .trim()
            .to_string();
        if !item.is_object() {
            return Err("image memory must be an object".into());
        }
        item["value"] = json!(value);
        if !matches!(
            item["memory_type"].as_str(),
            Some("UserMemory" | "LongTermMemory")
        ) {
            item["memory_type"] = json!("LongTermMemory");
        }
        let mut tags = item["tags"].as_array().cloned().unwrap_or_default();
        if tags.iter().any(|tag| !tag.is_string()) {
            return Err("image tags must be strings".into());
        }
        for tag in ["image", "visual"] {
            if !tags.iter().any(|value| {
                value
                    .as_str()
                    .is_some_and(|value| value.eq_ignore_ascii_case(tag))
            }) {
                tags.push(json!(tag));
            }
        }
        item["tags"] = json!(tags);
    }
    Ok(parsed)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vision_request_keeps_context_and_source() {
        let message = json!({"image_url":{"url":"https://example.test/image.png","detail":"high"}});
        let request = messages(&message, &["中文上下文".into()], Some("en")).unwrap();
        assert!(
            request[0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("中文上下文")
        );
        assert_eq!(request[0]["content"][1]["image_url"]["detail"], "high");
        assert_eq!(source(&message).unwrap()["type"], "image");
    }
    #[test]
    fn response_normalizes_visual_tags_without_fabricated_success() {
        let result = parse_analysis(
            r#"{"memory list":[{"value":" fact ","tags":["IMAGE"]}],"summary":"summary"}"#,
        )
        .unwrap();
        assert_eq!(result["memory list"][0]["value"], "fact");
        assert_eq!(result["memory list"][0]["tags"], json!(["IMAGE", "visual"]));
        assert!(parse_analysis("invalid").is_err());
        assert!(parse_analysis("{}").is_err());
        assert_eq!(
            parse_analysis(r#"{"summary":"actual description"}"#).unwrap()["memory list"][0]["value"],
            "actual description"
        );
    }
}
#[cfg(test)]
mod data_tests {
    use super::*;
    #[test]
    fn rejects_invalid_mismatched_or_empty_image_data() {
        for url in [
            "data:image/png;base64,!!!",
            "data:image/png;base64,",
            "data:image/jpeg;base64,aGVsbG8=",
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/png,hello",
        ] {
            assert!(validate_data_url(url).is_err());
        }
        assert!(validate_data_url("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=").is_ok());
    }
}
#[cfg(test)]
mod fast_tests {
    use super::*;
    #[test]
    fn fast_image_preserves_source_and_optional_embedding() {
        let message = json!({"image_url":{"url":"https://example.test/image.png","detail":"low"}});
        let info = json!({"user_id":"alice","session_id":"session","custom":"kept"});
        let item = parse_fast(&message, &info, true, &|_| Ok(vec![vec![1., 0.]])).unwrap();
        assert_eq!(item.metadata["memory_type"], "UserMemory");
        assert_eq!(item.metadata["sources"][0]["detail"], "low");
        assert_eq!(item.metadata["info"]["custom"], "kept");
        assert!(item.metadata["info"].get("user_id").is_none());
        assert!(
            parse_fast(&message, &info, false, &|_| panic!("no embedding needed"))
                .unwrap()
                .metadata["embedding"]
                .is_null()
        );
        assert!(parse_fast(&message, &info, true, &|_| Ok(vec![])).is_err());
    }
}
#[cfg(test)]
mod inline_reference_tests {
    use super::*;
    #[test]
    fn inline_data_stays_in_source_but_not_reference_embedding() {
        let url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let item = parse_fast(
            &json!({"image_url":{"url":url}}),
            &json!({}),
            true,
            &|texts| {
                assert_eq!(texts, ["[image_url]: [inline image data]"]);
                Ok(vec![vec![1.]])
            },
        )
        .unwrap();
        assert_eq!(item.metadata["sources"][0]["url"], url);
        assert_eq!(
            rebuild_from_source(&item.metadata["sources"][0]).unwrap()["image_url"]["url"],
            url
        );
        assert!(!item.memory.contains("base64"));
    }
}
