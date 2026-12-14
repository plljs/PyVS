//! Native bounded DOCX main-document text extraction, without filesystem unpacking.
use std::io::{Cursor, Read};
fn choice_supported(
    event: &quick_xml::events::BytesStart<'_>,
    namespaces: &std::collections::BTreeMap<String, String>,
    decoder: quick_xml::encoding::Decoder,
) -> Result<bool, String> {
    let mut required = None;
    for attribute in event.attributes() {
        let attribute = attribute.map_err(|_| "invalid DOCX choice attribute")?;
        if attribute.key.local_name().as_ref() == b"Requires" {
            required = Some(
                attribute
                    .decode_and_unescape_value(decoder)
                    .map_err(|_| "invalid DOCX choice requirement")?
                    .into_owned(),
            );
        }
    }
    let Some(required) = required.filter(|value| !value.trim().is_empty()) else {
        return Ok(false);
    };
    Ok(required.split_whitespace().all(|prefix| {
        namespaces.get(prefix).is_some_and(|uri| {
            matches!(
                uri.as_str(),
                "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                    | "http://schemas.openxmlformats.org/drawingml/2006/main"
                    | "http://schemas.openxmlformats.org/drawingml/2006/picture"
                    | "urn:schemas-microsoft-com:vml"
            )
        })
    }))
}
fn builtin_heading(style: &str) -> Option<usize> {
    style
        .to_ascii_lowercase()
        .strip_prefix("heading")
        .and_then(|value| value.trim().parse().ok())
        .filter(|level| (1..=6).contains(level))
}
fn paragraph_heading(
    event: &quick_xml::events::BytesStart<'_>,
    headings: &std::collections::BTreeMap<String, usize>,
    decoder: quick_xml::encoding::Decoder,
) -> Result<Option<usize>, String> {
    for attribute in event.attributes() {
        let attribute = attribute.map_err(|_| "invalid DOCX style attribute")?;
        if attribute.key.local_name().as_ref() == b"val" {
            let style = attribute
                .decode_and_unescape_value(decoder)
                .map_err(|_| "invalid DOCX style")?;
            return Ok(headings
                .get(style.as_ref())
                .copied()
                .or_else(|| builtin_heading(&style)));
        }
    }
    Ok(None)
}
fn style_headings(xml: &str) -> Result<std::collections::BTreeMap<String, usize>, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut styles = std::collections::BTreeMap::<String, (Option<String>, Option<usize>)>::new();
    let mut current = None;
    loop {
        match reader.read_event().map_err(|_| "invalid DOCX styles XML")? {
            Event::Start(event) | Event::Empty(event) => {
                let local = event.local_name();
                let mut value = None;
                for attribute in event.attributes() {
                    let attribute = attribute.map_err(|_| "invalid DOCX style attribute")?;
                    if attribute.key.local_name().as_ref()
                        == if local.as_ref() == b"style" {
                            b"styleId".as_slice()
                        } else {
                            b"val".as_slice()
                        }
                    {
                        value = Some(
                            attribute
                                .decode_and_unescape_value(reader.decoder())
                                .map_err(|_| "invalid DOCX style value")?
                                .into_owned(),
                        );
                    }
                }
                match local.as_ref() {
                    b"style" => {
                        current = value;
                        if let Some(id) = &current {
                            styles.insert(id.clone(), (None, None));
                        }
                    }
                    b"basedOn" => {
                        if let Some(id) = &current {
                            styles.get_mut(id).unwrap().0 = value;
                        }
                    }
                    b"outlineLvl" => {
                        if let Some(id) = &current {
                            styles.get_mut(id).unwrap().1 = value
                                .and_then(|value| value.parse::<usize>().ok())
                                .filter(|level| *level < 6)
                                .map(|level| level + 1);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(event) if event.local_name().as_ref() == b"style" => current = None,
            Event::DocType(_) => return Err("DOCX style document type unsupported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    let mut resolved = std::collections::BTreeMap::new();
    for id in styles.keys() {
        let mut cursor = id.as_str();
        let mut seen = std::collections::BTreeSet::new();
        loop {
            if !seen.insert(cursor) {
                return Err("DOCX style inheritance cycle".into());
            }
            if let Some((_, Some(level))) = styles.get(cursor) {
                resolved.insert(id.clone(), *level);
                break;
            }
            if let Some(level) = builtin_heading(cursor) {
                resolved.insert(id.clone(), level);
                break;
            }
            let Some((parent, level)) = styles.get(cursor) else {
                break;
            };
            if let Some(level) = level {
                resolved.insert(id.clone(), *level);
                break;
            }
            let Some(parent) = parent else {
                break;
            };
            cursor = parent;
        }
    }
    Ok(resolved)
}
pub fn extract(bytes: &[u8]) -> Result<String, String> {
    const LIMIT: u64 = 10 * 1024 * 1024;
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "invalid DOCX archive")?;
    let images = crate::memos_docx_images::load(&mut archive)?;
    let notes = crate::memos_docx_notes::load(&mut archive)?;
    let headings = match archive.by_name("word/styles.xml") {
        Ok(styles) => {
            if styles.size() > 2 * 1024 * 1024 {
                return Err("DOCX styles exceed 2 MiB".into());
            }
            let mut xml = String::new();
            styles
                .take(2 * 1024 * 1024 + 1)
                .read_to_string(&mut xml)
                .map_err(|_| "DOCX styles read failed")?;
            if xml.len() > 2 * 1024 * 1024 {
                return Err("DOCX styles exceed 2 MiB".into());
            }
            style_headings(&xml)?
        }
        Err(zip::result::ZipError::FileNotFound) => Default::default(),
        Err(_) => return Err("DOCX styles archive error".into()),
    };
    let document = archive
        .by_name("word/document.xml")
        .map_err(|_| "DOCX main document missing")?;
    if document.size() > LIMIT {
        return Err("DOCX expanded document exceeds 10 MiB".into());
    }
    let mut xml = Vec::new();
    document
        .take(LIMIT + 1)
        .read_to_end(&mut xml)
        .map_err(|_| "DOCX document read failed")?;
    if xml.len() as u64 > LIMIT {
        return Err("DOCX expanded document exceeds 10 MiB".into());
    }
    let xml = String::from_utf8(xml).map_err(|_| "DOCX XML is not UTF-8")?;
    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut output = String::new();
    let mut in_text = false;
    let mut cell_depth = 0usize;
    let mut alternate = Vec::<bool>::new();
    let mut skipped = 0usize;
    let mut namespaces = vec![std::collections::BTreeMap::<String, String>::new()];
    loop {
        use quick_xml::events::Event;
        let event = reader.read_event().map_err(|_| "invalid DOCX XML")?;
        if let Event::Start(start) = &event {
            if namespaces.len() > 256 {
                return Err("DOCX XML nesting exceeds 256 levels".into());
            }
            let mut scope = namespaces.last().unwrap().clone();
            for attribute in start.attributes() {
                let attribute = attribute.map_err(|_| "invalid DOCX namespace attribute")?;
                if let Some(prefix) = attribute.key.as_ref().strip_prefix(b"xmlns:") {
                    let prefix = std::str::from_utf8(prefix)
                        .map_err(|_| "invalid DOCX namespace prefix")?
                        .to_owned();
                    scope.insert(
                        prefix,
                        attribute
                            .decode_and_unescape_value(reader.decoder())
                            .map_err(|_| "invalid DOCX namespace URI")?
                            .into_owned(),
                    );
                }
            }
            namespaces.push(scope);
        }
        if matches!(event, Event::End(_)) && namespaces.len() > 1 {
            namespaces.pop();
        }
        if skipped > 0 {
            match &event {
                Event::Start(_) => skipped += 1,
                Event::End(_) => skipped -= 1,
                Event::Eof => return Err("truncated DOCX alternate content".into()),
                _ => {}
            }
            continue;
        }
        if let Event::Start(start) = &event {
            match start.local_name().as_ref() {
                b"AlternateContent" => alternate.push(false),
                b"Choice" | b"Fallback" if !alternate.is_empty() => {
                    let selected = alternate.last_mut().unwrap();
                    if *selected
                        || (start.local_name().as_ref() == b"Choice"
                            && !choice_supported(
                                start,
                                namespaces.last().unwrap(),
                                reader.decoder(),
                            )?)
                    {
                        skipped = 1;
                        continue;
                    }
                    *selected = true;
                }
                _ => {}
            }
        }
        if let Event::End(end) = &event {
            if end.local_name().as_ref() == b"AlternateContent" {
                alternate.pop();
            }
        }
        match event {
            Event::Start(event) => match event.local_name().as_ref() {
                b"t" => in_text = true,
                b"tc" => cell_depth += 1,
                b"pStyle" if cell_depth == 0 => {
                    if let Some(level) = paragraph_heading(&event, &headings, reader.decoder())? {
                        output.push_str(&"#".repeat(level));
                        output.push(' ');
                    }
                }
                b"footnoteReference" | b"endnoteReference" => {
                    output.push_str(&crate::memos_docx_notes::reference(&event, &notes)?)
                }
                b"blip" | b"imagedata" => {
                    output.push_str(&crate::memos_docx_images::reference(&event, &images)?)
                }
                _ => {}
            },
            Event::End(event) => match event.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" if cell_depth > 0 => output.push_str(" / "),
                b"p" => output.push('\n'),
                b"tc" => {
                    if output.ends_with(" / ") {
                        output.truncate(output.len() - 3);
                    }
                    cell_depth = cell_depth.saturating_sub(1);
                    output.push('\t');
                }
                b"tr" => {
                    if output.ends_with('\t') {
                        output.pop();
                    }
                    output.push('\n');
                }
                _ => {}
            },
            Event::Empty(event) => match event.local_name().as_ref() {
                b"footnoteReference" | b"endnoteReference" => {
                    output.push_str(&crate::memos_docx_notes::reference(&event, &notes)?)
                }
                b"blip" | b"imagedata" => {
                    output.push_str(&crate::memos_docx_images::reference(&event, &images)?)
                }
                b"pStyle" if cell_depth == 0 => {
                    if let Some(level) = paragraph_heading(&event, &headings, reader.decoder())? {
                        output.push_str(&"#".repeat(level));
                        output.push(' ');
                    }
                }
                b"tc" => output.push('\t'),
                b"tab" => output.push('\t'),
                b"br" | b"cr" if cell_depth > 0 => output.push_str(" / "),
                b"br" | b"cr" => output.push('\n'),
                _ => {}
            },
            Event::Text(event) if in_text => {
                output.push_str(&event.decode().map_err(|_| "invalid DOCX text encoding")?)
            }
            Event::GeneralRef(event) if in_text => {
                let name = event.decode().map_err(|_| "invalid DOCX entity")?;
                let encoded = format!("&{name};");
                output.push_str(
                    &quick_xml::escape::unescape(&encoded)
                        .map_err(|_| "unsupported DOCX entity")?,
                );
            }
            Event::DocType(_) => return Err("DOCX external document type is unsupported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if output.trim().is_empty() {
        return Err("DOCX contains no main-document text".into());
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn doc(xml: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(xml.as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn docx_unicode_entities_paragraphs_tabs_and_breaks() {
        let bytes = doc(
            r#"<w:document xmlns:w="urn:word"><w:body><w:p><w:r><w:t>Hello &amp; 中文</w:t><w:tab/><w:t>world</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t><w:br/><w:t>line</w:t></w:r></w:p></w:body></w:document>"#,
        );
        assert_eq!(
            extract(&bytes).unwrap(),
            "Hello & 中文\tworld\nNext\nline\n"
        );
    }
    #[test]
    fn docx_tables_keep_rows_empty_cells_and_paragraph_boundaries() {
        let bytes = doc(
            r#"<w:document xmlns:w="urn:word"><w:body><w:tbl><w:tr><w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p/></w:tc><w:tc><w:p><w:r><w:t>中文</w:t></w:r></w:p><w:p><w:r><w:t>more</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#,
        );
        assert_eq!(extract(&bytes).unwrap(), "Name\tValue\n\t中文 / more\n");
        assert_eq!(
            crate::memos_file_content::text_from_bytes(bytes).unwrap(),
            "Name\tValue\n\t中文 / more\n"
        );
    }
    #[test]
    fn docx_heading_styles_feed_document_context() {
        let bytes = doc(
            r#"<w:document xmlns:w="urn:word"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Document title</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Section</w:t></w:r></w:p><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#,
        );
        let text = extract(&bytes).unwrap();
        assert_eq!(text, "# Document title\n## Section\nBody\n");
        let headers = crate::memos_markdown_context::extract_headers(&text);
        assert_eq!(headers[&0].level, 1);
        assert_eq!(headers[&1].level, 2);
        assert!(
            crate::memos_markdown_context::document_context(&headers, "report.docx")
                .unwrap()
                .contains("- Document title")
        );
    }
    #[test]
    fn alternate_choice_uses_namespace_capabilities() {
        let bytes = doc(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="urn:mc" xmlns:unknown="urn:unsupported"><w:body><mc:AlternateContent><mc:Choice Requires="unknown"><w:p><w:r><w:t>unsupported</w:t></w:r></w:p></mc:Choice><mc:Choice Requires="w"><w:p><w:r><w:t>supported</w:t></w:r></w:p></mc:Choice><mc:Fallback><w:p><w:r><w:t>fallback</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent></w:body></w:document>"#,
        );
        assert_eq!(extract(&bytes).unwrap(), "supported\n");
    }
    #[test]
    fn malformed_or_empty_docx_is_an_error() {
        assert!(extract(b"invalid").is_err());
        assert!(extract(&doc("<document><p></document>")).is_err());
        assert!(extract(&doc("<document/>")).is_err());
    }
}

#[cfg(test)]
mod style_tests {
    use super::*;
    #[test]
    fn custom_heading_inheritance_outline_and_cycles() {
        let headings=style_headings(r#"<w:styles xmlns:w="urn:word"><w:style w:styleId="Custom"><w:basedOn w:val="Heading2"/></w:style><w:style w:styleId="Child"><w:basedOn w:val="Custom"/></w:style><w:style w:styleId="Outline"><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#).unwrap();
        assert_eq!(headings["Custom"], 2);
        assert_eq!(headings["Child"], 2);
        assert_eq!(headings["Outline"], 1);
        assert!(style_headings(r#"<styles><style styleId="A"><basedOn val="B"/></style><style styleId="B"><basedOn val="A"/></style></styles>"#).is_err());
    }
}

#[cfg(test)]
mod style_archive_tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn actual_styles_part_resolves_paired_pstyle_and_explicit_override() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in [
            (
                "word/styles.xml",
                r#"<w:styles xmlns:w="urn:word"><w:style w:styleId="Heading2"><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:styleId="Child"><w:basedOn w:val="Heading2"/></w:style></w:styles>"#,
            ),
            (
                "word/document.xml",
                r#"<w:document xmlns:w="urn:word"><w:body><w:p><w:pPr><w:pStyle w:val="Child"></w:pStyle></w:pPr><w:r><w:t>Custom heading</w:t></w:r></w:p></w:body></w:document>"#,
            ),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        assert_eq!(extract(&bytes).unwrap(), "# Custom heading\n");
    }
}
