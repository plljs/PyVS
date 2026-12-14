//! Native Skills SKILL.md/ZIP encoding and upload parsing.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
};
pub const MAX_ARCHIVE: usize = 10 * 1024 * 1024;
pub const MAX_EXPANDED: usize = 50 * 1024 * 1024;
pub const MAX_FILES: usize = 1024;
pub fn safe_component(name: &str) -> Result<(), String> {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
    {
        return Err("unsafe skill path component".into());
    }
    Ok(())
}
fn display(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::memos_text_content::python_text(value, false))
}
fn truthy(value: &Value) -> bool {
    crate::memos_source_filter::truthy(value)
}
pub fn render_files(skill: &Value) -> Result<(String, BTreeMap<String, String>), String> {
    let object = skill.as_object().ok_or("skill must be object")?;
    let name = object
        .get("name")
        .unwrap_or(&json!("unnamed_skill"))
        .as_str()
        .ok_or("skill name must be text")?
        .replace(' ', "_")
        .to_lowercase();
    safe_component(&name)?;
    let description = object.get("description").map(display).unwrap_or_default();
    let mut md = format!("---\nname: {name}\ndescription: {description}\n---\n");
    if let Some(value) = object.get("trigger").filter(|v| truthy(v)) {
        md.push_str(&format!("\n## Trigger\n{}\n", display(value)));
    }
    if let Some(value) = object.get("procedure").filter(|v| truthy(v)) {
        let value = value.as_str().ok_or("skill procedure must be text")?;
        if !value.trim().is_empty() {
            md.push_str(&format!("\n## Procedure\n{value}\n"));
        }
    }
    for (key, heading, numbered) in [
        ("experience", "Experience", true),
        ("preference", "User Preferences", false),
    ] {
        if let Some(values) = object.get(key).filter(|v| truthy(v)) {
            let values = values.as_array().ok_or("skill list must be array")?;
            md.push_str(&format!("\n## {heading}\n"));
            for (i, value) in values.iter().enumerate() {
                md.push_str(&format!(
                    "{} {}\n",
                    if numbered {
                        format!("{}.", i + 1)
                    } else {
                        "-".into()
                    },
                    display(value)
                ));
            }
        }
    }
    if let Some(values) = object.get("examples").filter(|v| truthy(v)) {
        md.push_str("\n## Examples\n");
        for (i, value) in values
            .as_array()
            .ok_or("examples must be array")?
            .iter()
            .enumerate()
        {
            md.push_str(&format!(
                "\n### Example {}\n```markdown\n{}\n```\n",
                i + 1,
                display(value)
            ));
        }
    }
    let scripts = object
        .get("scripts")
        .and_then(Value::as_object)
        .filter(|v| !v.is_empty());
    let mut files = BTreeMap::new();
    if let Some(scripts) = scripts {
        md.push_str("\n## Scripts\nThis skill includes the following executable scripts:\n\n");
        for (key, value) in scripts {
            safe_component(key)?;
            md.push_str(&format!("- `./scripts/{key}`\n"));
            let filename = if key.ends_with(".py") {
                key.clone()
            } else {
                format!("{key}.py")
            };
            files.insert(
                format!("scripts/{filename}"),
                value.as_str().ok_or("script content must be text")?.into(),
            );
        }
    }
    if let Some(value) = object.get("tool").filter(|v| truthy(v)) {
        md.push_str(&format!("\n## Tool Usage\n{}\n", display(value)));
    }
    if let Some(others) = object
        .get("others")
        .and_then(Value::as_object)
        .filter(|v| !v.is_empty())
    {
        let inline = others
            .iter()
            .filter(|(k, _)| !k.ends_with(".md"))
            .collect::<Vec<_>>();
        let references = others
            .iter()
            .filter(|(k, _)| k.ends_with(".md"))
            .collect::<Vec<_>>();
        if !inline.is_empty() || !references.is_empty() {
            md.push_str("\n## Additional Information\n");
        }
        for (key, value) in inline {
            md.push_str(&format!("\n### {key}\n{}\n", display(value)));
        }
        if !references.is_empty() {
            md.push_str("\nSee also:\n");
            for (key, value) in references {
                safe_component(key)?;
                md.push_str(&format!("- [{key}](./reference/{key})\n"));
                files.insert(
                    format!("reference/{key}"),
                    value
                        .as_str()
                        .ok_or("reference content must be text")?
                        .into(),
                );
            }
        }
    }
    files.insert("SKILL.md".into(), md);
    if files.len() > MAX_FILES || files.values().map(String::len).sum::<usize>() > MAX_EXPANDED {
        return Err("skill files exceed archive limits".into());
    }
    Ok((name, files))
}
pub fn encode_zip(name: &str, files: &BTreeMap<String, String>) -> Result<Vec<u8>, String> {
    safe_component(name)?;
    if files.len() > MAX_FILES
        || files
            .values()
            .try_fold(0usize, |total, text| total.checked_add(text.len()))
            .is_none_or(|total| total > MAX_EXPANDED)
    {
        return Err("skill files exceed archive limits".into());
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, text) in files {
        validate_entry(path)?;
        writer
            .start_file(
                format!("{name}/{path}"),
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .map_err(|e| e.to_string())?;
        writer
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let bytes = writer.finish().map_err(|e| e.to_string())?.into_inner();
    if bytes.len() > MAX_ARCHIVE {
        return Err("skill ZIP exceeds 10 MiB".into());
    }
    Ok(bytes)
}
fn validate_entry(name: &str) -> Result<(), String> {
    let name = name.strip_suffix('/').unwrap_or(name);
    if name.len() > 4096 {
        return Err("ZIP path too long".into());
    }
    for part in name.split('/') {
        safe_component(part)?;
    }
    Ok(())
}
pub fn read_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if bytes.len() > MAX_ARCHIVE {
        return Err("skill ZIP exceeds 10 MiB".into());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > MAX_FILES {
        return Err("too many skill ZIP entries".into());
    }
    let mut total = 0usize;
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        validate_entry(file.name())?;
        if file
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("skill ZIP symlinks are forbidden".into());
        }
        if file.is_dir() {
            continue;
        }
        if !seen.insert(file.name().to_ascii_lowercase()) {
            return Err("ambiguous duplicate skill ZIP path".into());
        }
        let size = usize::try_from(file.size()).map_err(|_| "skill ZIP entry too large")?;
        total = total.checked_add(size).ok_or("ZIP size overflow")?;
        if size > MAX_ARCHIVE || total > MAX_EXPANDED {
            return Err("expanded skill ZIP exceeds limits".into());
        }
        let name = file.name().to_owned();
        let mut text = Vec::new();
        file.by_ref()
            .take(MAX_ARCHIVE as u64 + 1)
            .read_to_end(&mut text)
            .map_err(|e| e.to_string())?;
        if text.len() > MAX_ARCHIVE {
            return Err("expanded skill entry exceeds limit".into());
        }
        result.push((name, text));
    }
    Ok(result)
}
fn truncate(text: &str) -> String {
    text.chars().take(20).collect()
}
pub fn parse_zip(bytes: &[u8], fallback_name: &str) -> Result<Value, String> {
    let files = read_entries(bytes)?;
    let (path, raw) = files
        .iter()
        .find(|(p, _)| p.rsplit('/').next() == Some("SKILL.md"))
        .ok_or("SKILL.md not found in ZIP")?;
    let raw = std::str::from_utf8(raw)
        .map_err(|_| "SKILL.md is not UTF-8")?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let prefix = path.strip_suffix("SKILL.md").unwrap();
    let fm = regex::Regex::new(r"(?s)^---\s*\n(.*?)\n---").unwrap();
    let matched = fm.captures(&raw);
    let mut name = String::new();
    let mut description = String::new();
    if let Some(capture) = &matched {
        for line in capture[1].lines() {
            if let Some(value) = line.strip_prefix("name:") {
                name = value.trim().into();
            } else if let Some(value) = line.strip_prefix("description:") {
                description = value.trim().into();
            }
        }
    }
    if name.is_empty() {
        name = fallback_name.into();
    }
    let body = &raw[matched
        .as_ref()
        .map(|m| m.get(0).unwrap().end())
        .unwrap_or(0)..];
    let heading = regex::Regex::new(r"^#{1,6}\s").unwrap();
    let title = regex::Regex::new(r"^(#{1,6})\s+(.*)").unwrap();
    let mut boundaries = vec![0];
    for (i, ch) in body.char_indices() {
        if ch == '\n' && heading.is_match(&body[i + 1..]) {
            boundaries.push(i + 1);
        }
    }
    boundaries.push(body.len());
    let mut trigger = String::new();
    let mut procedure = String::new();
    let mut experience = Vec::new();
    let mut preference = Vec::new();
    let mut examples = Vec::new();
    let mut tool = Value::Null;
    for range in boundaries.windows(2) {
        let section = body[range[0]..range[1]].trim();
        let Some(capture) = title.captures(section) else {
            continue;
        };
        let content = section[capture.get(0).unwrap().end()..].trim();
        match capture[2].trim().to_lowercase().as_str() {
            "trigger" => trigger = truncate(content),
            "procedure" => procedure = truncate(content),
            "experience" => {
                experience = regex::Regex::new(r"(?m)^\d+\.\s+(.+)$")
                    .unwrap()
                    .captures_iter(content)
                    .map(|c| json!(truncate(c[1].trim())))
                    .collect()
            }
            "user preferences" => {
                preference = regex::Regex::new(r"(?m)^-\s+(.+)$")
                    .unwrap()
                    .captures_iter(content)
                    .map(|c| json!(truncate(c[1].trim())))
                    .collect()
            }
            "examples" => {
                examples = regex::Regex::new(r"(?s)```markdown\n(.*?)\n```")
                    .unwrap()
                    .captures_iter(content)
                    .map(|c| json!(truncate(c[1].trim())))
                    .collect()
            }
            "tool usage" => {
                tool = if content.is_empty() {
                    Value::Null
                } else {
                    json!(truncate(content))
                }
            }
            _ => {}
        }
    }
    let mut scripts = serde_json::Map::new();
    let mut others = serde_json::Map::new();
    for (path, text) in &files {
        if let Some(relative) = path.strip_prefix(prefix) {
            if let Some(filename) = relative
                .strip_prefix("scripts/")
                .filter(|v| !v.contains('/') && v.ends_with(".py"))
            {
                scripts.insert(
                    filename.into(),
                    json!(truncate(
                        std::str::from_utf8(text).map_err(|_| "skill text file is not UTF-8")?
                    )),
                );
            }
            if let Some(filename) = relative
                .strip_prefix("reference/")
                .filter(|v| !v.contains('/') && v.ends_with(".md"))
            {
                others.insert(
                    filename.into(),
                    json!(truncate(
                        std::str::from_utf8(text).map_err(|_| "skill text file is not UTF-8")?
                    )),
                );
            }
        }
    }
    let mut result = json!({"name":name,"description":description,"tags":if trigger.is_empty(){vec![]}else{vec![trigger.clone()]},"procedure":procedure,"experience":experience,"preference":preference,"examples":examples,"tool":tool,"scripts":if scripts.is_empty(){Value::Null}else{json!(scripts)},"others":if others.is_empty(){Value::Null}else{json!(others)}});
    if !trigger.is_empty() {
        result["trigger"] = json!(trigger);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_actual_file_archive_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/skill_archive_reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let (name, files) = render_files(&case["skill"]).unwrap();
            assert_eq!(name, case["normalized_name"], "{}", case["name"]);
            assert_eq!(json!(files), case["files"], "{}", case["name"]);
            let bytes = encode_zip(&name, &files).unwrap();
            assert_eq!(
                parse_zip(&bytes, &name).unwrap(),
                case["parsed"],
                "{}",
                case["name"]
            );
        }
    }
    fn raw_zip(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn rejects_archive_traversal_windows_devices_duplicates_and_symlinks() {
        for path in [
            "../SKILL.md",
            "/SKILL.md",
            "C:/SKILL.md",
            "skill/../SKILL.md",
            "skill\\SKILL.md",
            "CON/SKILL.md",
            "skill/NUL.py",
            "skill/file.",
        ] {
            assert!(read_entries(&raw_zip(path, b"text")).is_err(), "{path}");
        }
        assert!(render_files(&json!({"name":"../../escape"})).is_err());
        assert!(render_files(&json!({"name":"safe","scripts":{"../escape":"text"}})).is_err());
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .add_symlink(
                "skill/link",
                "outside",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        assert!(read_entries(&writer.finish().unwrap().into_inner()).is_err());
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for path in ["skill/SKILL.md", "skill/skill.md"] {
            writer
                .start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"test").unwrap();
        }
        assert!(read_entries(&writer.finish().unwrap().into_inner()).is_err());
    }
    #[test]
    fn normalizes_python_universal_newlines_and_ignores_binary_assets() {
        let files=BTreeMap::from([("SKILL.md".into(),"---\r\nname: skill\r\ndescription: desc\r\n---\r\n## Trigger\r\ntrigger\r\n## Examples\r\n```markdown\r\ntext\r\n```\r\n".into())]);
        let bytes = encode_zip("skill", &files).unwrap();
        let parsed = parse_zip(&bytes, "fallback").unwrap();
        assert_eq!(parsed["trigger"], "trigger");
        assert_eq!(parsed["examples"], json!(["text"]));
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, bytes) in [
            ("skill/SKILL.md", b"## Trigger\nhi".as_slice()),
            ("skill/assets/image.png", b"\xff\x00".as_slice()),
        ] {
            writer
                .start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        assert_eq!(
            parse_zip(&writer.finish().unwrap().into_inner(), "fallback").unwrap()["name"],
            "fallback"
        );
    }
}
