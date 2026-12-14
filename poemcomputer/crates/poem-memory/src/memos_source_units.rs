//! Expand mixed source records into processing units while retaining original group identity.
use crate::memos::TextualMemoryItem;
use serde_json::{Value, json};
pub fn processing_units(original: &[TextualMemoryItem]) -> Vec<(usize, TextualMemoryItem)> {
    let mut output = Vec::new();
    for (index, raw) in original.iter().enumerate() {
        let Some(sources) = raw.metadata["sources"].as_array() else {
            output.push((index, raw.clone()));
            continue;
        };
        if sources.len() < 2
            || !sources.iter().any(|source| {
                matches!(
                    source["type"].as_str(),
                    Some("image" | "image_url" | "file" | "input_audio")
                )
            })
        {
            output.push((index, raw.clone()));
            continue;
        }
        let text_sources = sources
            .iter()
            .filter(|source| {
                !matches!(
                    source["type"].as_str(),
                    Some("image" | "image_url" | "file" | "input_audio")
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        if !text_sources.is_empty() {
            let mut unit = raw.clone();
            let texts = text_sources
                .iter()
                .filter_map(|source| source["content"].as_str())
                .collect::<Vec<_>>();
            if !texts.is_empty() {
                unit.memory = texts.join("\n");
            }
            unit.metadata["sources"] = Value::Array(text_sources);
            output.push((index, unit));
        }
        for source in sources.iter().filter(|source| {
            matches!(
                source["type"].as_str(),
                Some("image" | "image_url" | "file" | "input_audio")
            )
        }) {
            let mut unit = raw.clone();
            unit.metadata["sources"] = json!([source]);
            if let Some(content) = source["content"].as_str() {
                unit.memory = content.to_owned();
            }
            output.push((index, unit));
        }
    }
    output
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_units_preserve_parent_ids_and_every_media_source() {
        let mut raw = TextualMemoryItem::new("mixed original");
        raw.metadata = json!({"sources":[{"type":"chat","content":"text"},{"type":"image","url":"https://example.com/image"},{"type":"file","content":"document","file_info":{"filename":"file.txt"}}]});
        let units = processing_units(&[raw.clone()]);
        assert_eq!(units.len(), 3);
        assert!(
            units
                .iter()
                .all(|(index, unit)| *index == 0 && unit.id == raw.id)
        );
        assert_eq!(units[0].1.memory, "text");
        assert_eq!(units[1].1.metadata["sources"][0]["type"], "image");
        assert_eq!(units[2].1.memory, "document");
        assert_eq!(raw.memory, "mixed original");
    }
}
