//! File payload resolution; external references require guarded IO adapters.
use base64::Engine;
use serde_json::Value;

#[derive(Debug, PartialEq, Eq)]
pub enum FilePayload {
    Text(String),
    Remote(String),
    Local(String),
}
pub const FILE_INPUT_LIMIT: usize = 10 * 1024 * 1024;
pub fn check_encoded_size(encoded: &str) -> Result<(), String> {
    if encoded.len() > FILE_INPUT_LIMIT.div_ceil(3) * 4 {
        return Err("encoded file payload exceeds 10 MiB".into());
    }
    Ok(())
}
fn decode_base64(encoded: &str) -> Result<Vec<u8>, String> {
    check_encoded_size(encoded)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "invalid file base64 payload")?;
    if bytes.len() > FILE_INPUT_LIMIT {
        return Err("decoded file payload exceeds 10 MiB".into());
    }
    Ok(bytes)
}

pub fn resolve(message: &Value) -> Result<FilePayload, String> {
    let file = message
        .get("file")
        .and_then(Value::as_object)
        .ok_or("file message requires file information")?;
    if let Some(data) = file
        .get("file_data")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let url = data.strip_prefix('@').unwrap_or(data);
        if url.starts_with("http://") || url.starts_with("https://") {
            return Ok(FilePayload::Remote(url.into()));
        }
        if data.starts_with("file://") {
            return Ok(FilePayload::Local(data.into()));
        }
        if let Some(encoded) = data.strip_prefix("data:") {
            let (header, body) = encoded.split_once(',').ok_or("invalid file data URL")?;
            if !header.split(';').any(|part| part == "base64") {
                return Err("file data URL requires base64 encoding".into());
            }
            let bytes = decode_base64(body)?;
            return decode_text(bytes);
        }
        if data.chars().count() > 100
            && data
                .chars()
                .take(100)
                .all(|ch| ch.is_ascii_alphanumeric() || "+/=".contains(ch))
        {
            let bytes = decode_base64(data)?;
            return decode_text(bytes);
        }
        // Explicit path field avoids treating arbitrary document text as a path.
        if file.get("path").and_then(Value::as_str) == Some(data) {
            return Ok(FilePayload::Local(data.into()));
        }
        if data.len() > FILE_INPUT_LIMIT {
            return Err("inline file text exceeds 10 MiB".into());
        }
        return Ok(FilePayload::Text(data.into()));
    }
    if let Some(path) = file
        .get("path")
        .or_else(|| file.get("file_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Ok(FilePayload::Local(path.into()));
    }
    Err("file message has no content or reference".into())
}
fn decode_text(bytes: Vec<u8>) -> Result<FilePayload, String> {
    text_from_bytes(bytes).map(FilePayload::Text)
}
pub fn text_from_bytes(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.len() > FILE_INPUT_LIMIT {
        return Err("file input exceeds 10 MiB".into());
    }
    if bytes.starts_with(b"PK\x03\x04") {
        // ZIP entry names are stored in the central directory, but scanning the
        // bounded archive bytes is enough to distinguish ordinary DOCX files
        // from XLSX without trusting a caller-supplied extension.
        if bytes
            .windows(b"xl/workbook.xml".len())
            .any(|w| w == b"xl/workbook.xml")
        {
            return crate::memos_xlsx::extract(&bytes);
        }
        if bytes
            .windows(b"ppt/presentation.xml".len())
            .any(|w| w == b"ppt/presentation.xml")
        {
            return crate::memos_pptx::extract(&bytes);
        }
        return crate::memos_docx::extract(&bytes);
    }
    // Legacy Excel workbooks are OLE2 compound files (BIFF), identified by
    // the fixed CFB signature rather than their filename extension.
    if bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return crate::memos_xls::extract(&bytes);
    }
    if bytes.starts_with(b"%PDF-") {
        return crate::memos_pdf::extract(&bytes);
    }
    if bytes.starts_with(b"{\\rtf") {
        return extract_rtf(&bytes);
    }
    let text =
        String::from_utf8(bytes).map_err(|_| "binary file payload requires a format parser")?;
    if text.contains('\0') {
        return Err("binary file payload requires a format parser".into());
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if crate::memos_html::looks_like_html(text) {
        return crate::memos_html::extract(text);
    }
    Ok(text.to_owned())
}

/// Extract the text-bearing subset of RTF without invoking an external converter.
/// Formatting controls are ignored; document metadata and embedded objects are skipped.
fn extract_rtf(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > FILE_INPUT_LIMIT {
        return Err("file input exceeds 10 MiB".into());
    }
    let input = std::str::from_utf8(bytes).map_err(|_| "RTF payload must be ASCII/UTF-8")?;
    if !input.starts_with("{\\rtf") || !input.trim_end().ends_with('}') {
        return Err("malformed RTF document".into());
    }
    let data = input.as_bytes();
    let mut out = String::new();
    let mut skip = Vec::<bool>::new();
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'{' => {
                skip.push(skip.last().copied().unwrap_or(false));
                i += 1;
            }
            b'}' => {
                if skip.pop().is_none() {
                    return Err("malformed RTF groups".into());
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= data.len() {
                    break;
                }
                let c = data[i];
                if !c.is_ascii_alphabetic() {
                    i += 1;
                    if c == b'\\' || c == b'{' || c == b'}' {
                        if !skip.last().copied().unwrap_or(false) {
                            out.push(c as char);
                        }
                    } else if c == b'\'' && i + 1 < data.len() {
                        let hex = std::str::from_utf8(&data[i..i + 2]).unwrap_or("");
                        if let Ok(byte) = u8::from_str_radix(hex, 16) {
                            if !skip.last().copied().unwrap_or(false) && byte.is_ascii() {
                                out.push(byte as char);
                            }
                        }
                        i += 2;
                    } else if c == b'~' && !skip.last().copied().unwrap_or(false) {
                        out.push(' ');
                    }
                    continue;
                }
                let start = i;
                while i < data.len() && data[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = std::str::from_utf8(&data[start..i]).unwrap_or("");
                let sign = if i < data.len() && data[i] == b'-' {
                    i += 1;
                    -1i32
                } else {
                    1
                };
                let nstart = i;
                while i < data.len() && data[i].is_ascii_digit() {
                    i += 1;
                }
                let number = if i > nstart {
                    std::str::from_utf8(&data[nstart..i])
                        .ok()
                        .and_then(|v| v.parse::<i32>().ok())
                        .map(|v| v * sign)
                } else {
                    None
                };
                if i < data.len() && data[i] == b' ' {
                    i += 1;
                }
                if word == "*" {
                    if let Some(last) = skip.last_mut() {
                        *last = true;
                    }
                }
                if matches!(
                    word,
                    "fonttbl"
                        | "colortbl"
                        | "stylesheet"
                        | "info"
                        | "pict"
                        | "object"
                        | "header"
                        | "footer"
                ) {
                    if let Some(last) = skip.last_mut() {
                        *last = true;
                    }
                }
                if !skip.last().copied().unwrap_or(false) {
                    match word {
                        "par" | "line" => out.push('\n'),
                        "tab" => out.push('\t'),
                        "u" => {
                            if let Some(n) = number {
                                if let Some(ch) = char::from_u32((n as i16 as u16) as u32) {
                                    out.push(ch);
                                }
                            }
                            // RTF Unicode controls are followed by an ANSI fallback character.
                            if i < data.len()
                                && data[i] != b'\\'
                                && data[i] != b'{'
                                && data[i] != b'}'
                            {
                                i += 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                if !skip.last().copied().unwrap_or(false) && b.is_ascii() {
                    out.push(b as char);
                }
                i += 1;
            }
        }
    }
    if !skip.is_empty() {
        return Err("malformed RTF groups".into());
    }
    let cleaned = out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if cleaned.is_empty() {
        return Err("RTF document contains no text".into());
    }
    Ok(cleaned)
}
/// Resolve each complete fast-file batch once. Empty entries mark sibling
/// reference chunks covered by the first entry's complete document extraction.
pub fn reader_documents(
    items: &[crate::memos::TextualMemoryItem],
) -> Result<Vec<Option<String>>, String> {
    // This is the self-contained/offline reader used by library callers.  The
    // CLI supplies a guarded HTTP adapter for remote references; local files
    // can be resolved here without a service dependency.
    reader_documents_with(items, &|payload| match payload {
        FilePayload::Text(text) => Ok(text),
        FilePayload::Remote(_) => {
            Err("file reader remote download requires a guarded adapter".into())
        }
        FilePayload::Local(reference) => {
            let path = if reference.starts_with("file://") {
                url::Url::parse(&reference)
                    .map_err(|_| "invalid file URL")?
                    .to_file_path()
                    .map_err(|_| "file URL is not a local path")?
            } else {
                std::path::PathBuf::from(reference)
            };
            let metadata =
                std::fs::metadata(&path).map_err(|error| format!("cannot read file: {error}"))?;
            if !metadata.is_file() {
                return Err("file reference is not a regular file".into());
            }
            if metadata.len() > FILE_INPUT_LIMIT as u64 {
                return Err("file input exceeds 10 MiB".into());
            }
            let bytes =
                std::fs::read(path).map_err(|error| format!("cannot read file: {error}"))?;
            text_from_bytes(bytes)
        }
    })
}
pub fn reader_documents_with(
    items: &[crate::memos::TextualMemoryItem],
    read: &dyn Fn(FilePayload) -> Result<String, String>,
) -> Result<Vec<Option<String>>, String> {
    use std::collections::BTreeMap;
    let mut result = items
        .iter()
        .map(|item| Some(item.memory.clone()))
        .collect::<Vec<_>>();
    let mut groups: BTreeMap<String, Vec<(usize, usize, usize)>> = BTreeMap::new();
    let mut resolved: BTreeMap<String, String> = BTreeMap::new();
    let mut pending = Vec::new();
    for (position, item) in items.iter().enumerate() {
        // Reader output is persisted across versions and may contain malformed
        // or incomplete metadata.  Avoid indexing JSON directly here: the
        // Python reader reports a validation error for missing file sources,
        // while a direct `[0]` access would panic the whole process.
        let sources = item
            .metadata
            .get("sources")
            .and_then(Value::as_array)
            .ok_or("file reader item sources must be an array")?;
        let source = sources
            .first()
            .ok_or("file reader item sources must contain an entry")?;
        if source["type"] != "file" {
            continue;
        }
        let message = crate::memos_file_source::rebuild_from_source(source)?;
        let key = crate::memos_file_source::document_identity(source)?;
        pending.push((position, key.clone(), message));
        if source["chunk_index"].is_null() && source["chunk_total"].is_null() {
            continue;
        }
        let index = source["chunk_index"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid file chunk index")?;
        let total = source["chunk_total"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v > 0)
            .ok_or("invalid file chunk total")?;
        if index >= total {
            return Err("file chunk index exceeds total".into());
        }
        groups
            .entry(key)
            .or_default()
            .push((position, index, total));
    }
    for group in groups.values_mut() {
        group.sort_by_key(|(_, index, _)| *index);
        let total = group[0].2;
        if group.len() != total
            || group
                .iter()
                .enumerate()
                .any(|(expected, (_, index, count))| *index != expected || *count != total)
        {
            return Err("file reader requires a complete unique chunk batch".into());
        }
        for (position, _, _) in group.iter().skip(1) {
            result[*position] = None;
        }
    }
    for (position, key, message) in pending {
        if result[position].is_none() {
            continue;
        }
        let text = if let Some(text) = resolved.get(&key) {
            text.clone()
        } else {
            let text = read(resolve(&message)?)?;
            resolved.insert(key, text.clone());
            text
        };
        result[position] = Some(text);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn resolves_text_and_external_references() {
        assert_eq!(
            resolve(&json!({"file":{"file_data":"document"}})).unwrap(),
            FilePayload::Text("document".into())
        );
        assert_eq!(
            resolve(&json!({"file":{"file_data":"@https://example.test/doc"}})).unwrap(),
            FilePayload::Remote("https://example.test/doc".into())
        );
        assert_eq!(
            resolve(&json!({"file":{"file_id":"/doc.md"}})).unwrap(),
            FilePayload::Local("/doc.md".into())
        );
    }
    #[test]
    fn decodes_utf8_and_rejects_binary_or_invalid_payload() {
        let text = "中文 document😀";
        let encoded = base64::engine::general_purpose::STANDARD.encode(text);
        assert_eq!(
            resolve(&json!({"file":{"file_data":format!("data:text/plain;base64,{encoded}")}}))
                .unwrap(),
            FilePayload::Text(text.into())
        );
        for data in [
            "data:text/plain;base64,!!!",
            "data:application/octet-stream;base64,/w==",
            "data:text/plain;base64,AA==",
            "data:text/plain,hello",
        ] {
            assert!(resolve(&json!({"file":{"file_data":data}})).is_err());
        }
    }

    #[test]
    fn extracts_simple_rtf_fixture_and_skips_metadata() {
        let fixture = br#"{\rtf1\ansi{\fonttbl{\f0 Arial;}}Hello \b brave\b0 world\par Second \u20320? line}"#;
        assert_eq!(
            text_from_bytes(fixture.to_vec()).unwrap(),
            "Hello braveworld\nSecond 你 line"
        );
        assert!(text_from_bytes(br#"{\rtf1 unfinished"#.to_vec()).is_err());
    }
}
#[cfg(test)]
mod batch_tests {
    use super::*;
    use serde_json::json;
    fn item(index: usize, total: usize) -> crate::memos::TextualMemoryItem {
        let mut item = crate::memos::TextualMemoryItem::new("reference marker");
        item.metadata = json!({"sources":[{"type":"file","chunk_index":index,"chunk_total":total,"file_info":{"file_data":"actual document","filename":"report.txt"}}]});
        item
    }
    #[test]
    fn complete_batch_resolves_once_and_partial_batch_fails() {
        let docs = reader_documents(&[item(1, 2), item(0, 2)]).unwrap();
        assert_eq!(docs, vec![None, Some("actual document".into())]);
        assert!(reader_documents(&[item(1, 2)]).is_err());
        assert!(reader_documents(&[item(0, 2), item(0, 2)]).is_err());
        assert!(reader_documents(&[item(0, 2), item(1, 3)]).is_err());
    }
}
#[cfg(test)]
mod io_preflight_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn malformed_batch_performs_no_io() {
        let mut item = crate::memos::TextualMemoryItem::new("ref");
        item.metadata = json!({"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"file_data":"https://example.test/doc"}}]});
        let calls = std::cell::Cell::new(0);
        assert!(
            reader_documents_with(&[item], &|_| {
                calls.set(calls.get() + 1);
                Ok("text".into())
            })
            .is_err()
        );
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn missing_or_empty_sources_is_reported_as_validation_error() {
        let mut missing = crate::memos::TextualMemoryItem::new("ref");
        missing.metadata = json!({});
        assert_eq!(
            reader_documents(&[missing]).unwrap_err(),
            "file reader item sources must be an array"
        );
        let mut empty = crate::memos::TextualMemoryItem::new("ref");
        empty.metadata = json!({"sources": []});
        assert_eq!(
            reader_documents(&[empty]).unwrap_err(),
            "file reader item sources must contain an entry"
        );
    }

    #[test]
    fn local_path_is_resolved_by_default_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "offline document").unwrap();
        let mut item = crate::memos::TextualMemoryItem::new("reference");
        item.metadata =
            json!({"sources":[{"type":"file","file_info":{"path":path.to_string_lossy()}}]});
        let docs = reader_documents(&[item]).unwrap();
        assert_eq!(docs, vec![Some("offline document".into())]);
    }
}
#[cfg(test)]
mod size_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn oversized_payloads_fail_before_decoding_or_cloning() {
        let text = "a".repeat(FILE_INPUT_LIMIT.div_ceil(3) * 4 + 1);
        let message = json!({"file":{"file_data":format!("data:text/plain;base64,{text}")}});
        assert!(resolve(&message).unwrap_err().contains("exceeds"));
        assert!(
            crate::memos_file_fast::content_reference(&message)
                .unwrap_err()
                .contains("exceeds")
        );
        assert!(
            text_from_bytes(vec![b'a'; FILE_INPUT_LIMIT + 1])
                .unwrap_err()
                .contains("exceeds")
        );
    }
}
