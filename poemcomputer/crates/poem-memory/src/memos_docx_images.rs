//! Bounded embedded DOCX image relationships, without archive extraction.
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};
pub fn load(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
) -> Result<BTreeMap<String, String>, String> {
    let xml = match archive.by_name("word/_rels/document.xml.rels") {
        Ok(part) => {
            if part.size() > 2 * 1024 * 1024 {
                return Err("DOCX relationships exceed 2 MiB".into());
            }
            let mut xml = String::new();
            part.take(2 * 1024 * 1024 + 1)
                .read_to_string(&mut xml)
                .map_err(|_| "DOCX relationships read failed")?;
            if xml.len() > 2 * 1024 * 1024 {
                return Err("DOCX relationships exceed 2 MiB".into());
            }
            xml
        }
        Err(zip::result::ZipError::FileNotFound) => return Ok(BTreeMap::new()),
        Err(_) => return Err("DOCX relationship archive error".into()),
    };
    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut relationships = Vec::new();
    loop {
        use quick_xml::events::Event;
        match reader
            .read_event()
            .map_err(|_| "invalid DOCX relationships XML")?
        {
            Event::Start(event) | Event::Empty(event)
                if event.local_name().as_ref() == b"Relationship" =>
            {
                let mut values = BTreeMap::new();
                for attribute in event.attributes() {
                    let attribute = attribute.map_err(|_| "invalid DOCX relationship attribute")?;
                    let name =
                        String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|_| "invalid DOCX relationship value")?
                        .into_owned();
                    values.insert(name, value);
                }
                if values
                    .get("Type")
                    .is_some_and(|kind| kind.ends_with("/image"))
                {
                    if values
                        .get("TargetMode")
                        .is_some_and(|mode| mode.eq_ignore_ascii_case("External"))
                    {
                        return Err(
                            "DOCX external image relationship requires a guarded resolver".into(),
                        );
                    }
                    relationships.push((
                        values
                            .remove("Id")
                            .ok_or("DOCX image relationship ID missing")?,
                        values
                            .remove("Target")
                            .ok_or("DOCX image relationship target missing")?,
                    ));
                }
            }
            Event::DocType(_) => return Err("DOCX relationship document type unsupported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    let mut images = BTreeMap::new();
    let mut total = 0u64;
    for (id, target) in relationships {
        let target = target.strip_prefix("/word/").unwrap_or(&target);
        if !target.starts_with("media/")
            || target.contains('\\')
            || target
                .split('/')
                .any(|part| matches!(part, ".." | "." | ""))
        {
            return Err("unsupported DOCX image archive path".into());
        }
        let mime = match target
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => return Err("unsupported DOCX embedded image format".into()),
        };
        let image = archive
            .by_name(&format!("word/{target}"))
            .map_err(|_| "DOCX embedded image missing")?;
        total = total
            .checked_add(image.size())
            .ok_or("DOCX media size overflow")?;
        if total > 10 * 1024 * 1024 {
            return Err("DOCX media exceeds 10 MiB".into());
        }
        let mut bytes = Vec::new();
        image
            .take(10 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "DOCX image read failed")?;
        if bytes.len() > 10 * 1024 * 1024 {
            return Err("DOCX media exceeds 10 MiB".into());
        }
        use base64::Engine;
        let url = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        crate::memos_image_reader::validate_data_url(&url)?;
        if images.insert(id, url).is_some() {
            return Err("duplicate DOCX image relationship ID".into());
        }
    }
    Ok(images)
}
pub fn reference(
    event: &quick_xml::events::BytesStart<'_>,
    images: &BTreeMap<String, String>,
) -> Result<String, String> {
    for attribute in event.attributes() {
        let attribute = attribute.map_err(|_| "invalid DOCX drawing attribute")?;
        if attribute.key.local_name().as_ref() == b"embed"
            || (event.local_name().as_ref() == b"imagedata"
                && attribute.key.local_name().as_ref() == b"id")
        {
            let id = std::str::from_utf8(&attribute.value).map_err(|_| "invalid DOCX image ID")?;
            let url = images
                .get(id)
                .ok_or("DOCX drawing image relationship missing")?;
            return Ok(format!("![Embedded image]({url})"));
        }
    }
    Err("DOCX drawing has no supported embedded image".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn package(target: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let files=[("word/document.xml",r#"<w:document xmlns:w="urn:word" xmlns:a="urn:drawing" xmlns:r="urn:rels"><w:body><w:p><w:r><w:t>Picture</w:t><a:blip r:embed="rId1"/></w:r></w:p></w:body></w:document>"#.to_owned()),("word/_rels/document.xml.rels",format!(r#"<Relationships><Relationship Id="rId1" Type="urn:test/image" Target="{target}"/></Relationships>"#))];
        for (name, text) in files {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer
            .start_file(
                "word/media/image.png",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        use base64::Engine;
        writer.write_all(&base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=").unwrap()).unwrap();
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn embedded_image_becomes_vision_reference_and_unsafe_targets_fail() {
        let text = crate::memos_docx::extract(&package("media/image.png")).unwrap();
        assert!(text.starts_with("Picture![Embedded image](data:image/png;base64,"));
        let images = crate::memos_markdown_images::extract(&text);
        assert_eq!(images.len(), 1);
        crate::memos_image_reader::validate_data_url(&images[0].url).unwrap();
        assert!(crate::memos_docx::extract(&package("../media/image.png")).is_err());
        assert!(crate::memos_docx::extract(&package("media/missing.png")).is_err());
    }
}

#[cfg(test)]
mod alternate_tests {
    use super::*;
    use std::io::Write;
    fn package(xml: &str) -> Vec<u8> {
        let mut original = zip::ZipArchive::new(Cursor::new(include_bytes!(
            "../tests/fixtures/picture.docx"
        )))
        .unwrap();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..original.len() {
            let mut file = original.by_index(index).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            writer
                .start_file(file.name(), zip::write::SimpleFileOptions::default())
                .unwrap();
            if file.name() == "word/document.xml" {
                writer.write_all(xml.as_bytes()).unwrap();
            } else {
                writer.write_all(&bytes).unwrap();
            }
        }
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn vml_and_alternate_fallback_do_not_duplicate_pictures() {
        let root = r#"<w:document xmlns:w="urn:word" xmlns:a="urn:drawing" xmlns:v="urn:vml" xmlns:r="urn:rels" xmlns:mc="urn:mc"><w:body><w:p><w:r>"#;
        let tail = "</w:r></w:p></w:body></w:document>";
        for middle in [
            r#"<v:imagedata r:id="rId1"/>"#,
            r#"<mc:AlternateContent><mc:Choice Requires="a"><a:blip r:embed="rId1"/></mc:Choice><mc:Fallback><v:imagedata r:id="rId1"/></mc:Fallback></mc:AlternateContent>"#,
        ] {
            let text =
                crate::memos_docx::extract(&package(&format!("{root}{middle}{tail}"))).unwrap();
            assert_eq!(crate::memos_markdown_images::extract(&text).len(), 1);
        }
    }
}
