//! Text for embedding canonical multimodal parts without serialized binary payloads.
use serde_json::Value;
pub fn reference_text(value: &Value) -> Result<String, String> {
    if let Some(parts) = value.as_array() {
        return parts
            .iter()
            .map(part)
            .collect::<Result<Vec<_>, _>>()
            .map(|parts| parts.join(" "));
    }
    if value.is_object() && value["type"].is_string() {
        return part(value);
    }
    if value.is_null() {
        return Ok(String::new());
    }
    Ok(crate::memos_text_content::python_text(value, false))
}
fn part(value: &Value) -> Result<String, String> {
    match value["type"].as_str() {
        Some("text") => Ok(value["text"].as_str().unwrap_or("").to_owned()),
        Some("refusal") => Ok(value["refusal"].as_str().unwrap_or("").to_owned()),
        Some("file") => crate::memos_file_fast::content_reference(value),
        Some("image_url") => {
            let source = crate::memos_image_reader::source(value)?;
            let url = source["url"].as_str().ok_or("image URL missing")?;
            Ok(if url.starts_with("data:image/") {
                "[image_url: inline image]".into()
            } else {
                format!("[image_url: {url}]")
            })
        }
        Some("input_audio") => Ok(format!(
            "[input_audio: {}]",
            value["input_audio"]["format"].as_str().unwrap_or("wav")
        )),
        Some(kind) => Ok(format!("[{kind}]")),
        None => Ok(crate::memos_text_content::python_text(value, false)),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn text_and_file_references_preserve_useful_context_without_binary() {
        let value = json!([{"type":"text","text":"describe"},{"type":"image_url","image_url":{"url":"data:image/png;base64,SECRETBASE64"}},{"type":"input_audio","input_audio":{"data":"SECRETBASE64","format":"mp3"}},{"type":"file","file":{"file_data":"data:application/pdf;base64,SECRETBASE64","filename":"report.pdf"}}]);
        let output = reference_text(&value).unwrap();
        assert!(output.contains("describe"));
        assert!(output.contains("report.pdf"));
        assert!(output.contains("mp3"));
        assert!(!output.contains("SECRETBASE64"));
        assert_eq!(
            value[1]["image_url"]["url"],
            "data:image/png;base64,SECRETBASE64"
        );
    }
}
