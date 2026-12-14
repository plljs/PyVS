//! Bounded native text extraction for PowerPoint OOXML presentations.
use quick_xml::events::Event;
use std::io::{Cursor, Read};

const ENTRY_LIMIT: u64 = 10 * 1024 * 1024;

pub fn extract(bytes: &[u8]) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "invalid PPTX archive")?;
    let mut slides = Vec::new();
    for index in 1..=512 {
        let name = format!("ppt/slides/slide{index}.xml");
        match archive.by_name(&name) {
            Ok(file) => {
                if file.size() > ENTRY_LIMIT {
                    return Err("PPTX slide exceeds 10 MiB".into());
                }
                let mut xml = Vec::new();
                file.take(ENTRY_LIMIT + 1)
                    .read_to_end(&mut xml)
                    .map_err(|_| "PPTX slide read failed")?;
                if xml.len() as u64 > ENTRY_LIMIT {
                    return Err("PPTX slide exceeds 10 MiB".into());
                }
                let text = slide_text(&xml)?;
                if !text.is_empty() {
                    slides.push(text);
                }
            }
            Err(zip::result::ZipError::FileNotFound) if index == 1 => {
                return Err("PPTX presentation has no slides".into());
            }
            Err(zip::result::ZipError::FileNotFound) => break,
            Err(_) => return Err("PPTX slide archive error".into()),
        }
    }
    if slides.is_empty() {
        return Err("PPTX presentation contains no text".into());
    }
    Ok(slides.join("\n\n"))
}

fn slide_text(xml: &[u8]) -> Result<String, String> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut paragraphs = Vec::new();
    let mut paragraph = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event().map_err(|_| "invalid PPTX slide XML")? {
            Event::Start(event) if event.local_name().as_ref() == b"t" => in_text = true,
            Event::Text(text) if in_text => {
                // xml_content normalizes XML line endings but does not decode entities.
                let raw =
                    std::str::from_utf8(text.as_ref()).map_err(|_| "invalid PPTX slide text")?;
                paragraph.push_str(&decode_xml_text(raw)?);
            }
            Event::GeneralRef(reference) if in_text => {
                let name = std::str::from_utf8(reference.as_ref())
                    .map_err(|_| "invalid PPTX slide entity")?;
                paragraph.push(match name.trim_end_matches(';') {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => return Err("invalid PPTX slide entity".into()),
                });
            }
            Event::End(event) if event.local_name().as_ref() == b"t" => in_text = false,
            Event::End(event) if event.local_name().as_ref() == b"p" => {
                let line = paragraph.trim().to_owned();
                if !line.is_empty() {
                    paragraphs.push(line);
                }
                paragraph.clear();
            }
            Event::DocType(_) => return Err("PPTX slide document type unsupported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(paragraphs.join("\n"))
}

fn decode_xml_text(raw: &str) -> Result<String, String> {
    let mut result = String::new();
    let mut rest = raw;
    while let Some(index) = rest.find('&') {
        result.push_str(&rest[..index]);
        let tail = &rest[index + 1..];
        let end = tail.find(';').ok_or("invalid PPTX slide entity")?;
        let entity = &tail[..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            value if value.starts_with("#x") => char::from_u32(
                u32::from_str_radix(&value[2..], 16).map_err(|_| "invalid PPTX slide entity")?,
            ),
            value if value.starts_with('#') => char::from_u32(
                value[1..]
                    .parse()
                    .map_err(|_| "invalid PPTX slide entity")?,
            ),
            _ => None,
        }
        .ok_or("invalid PPTX slide entity")?;
        result.push(ch);
        rest = &tail[end + 1..];
    }
    result.push_str(rest);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture() -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("ppt/presentation.xml", options).unwrap();
        archive.write_all(b"<presentation/>").unwrap();
        archive
            .start_file("ppt/slides/slide1.xml", options)
            .unwrap();
        archive.write_all(
            br#"<p:sld xmlns:p="p" xmlns:a="a"><p:sp><p:txBody><a:p><a:r><a:t>Title</a:t></a:r></a:p><a:p><a:r><a:t>First &amp; second</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"#,
        ).unwrap();
        archive
            .start_file("ppt/slides/slide2.xml", options)
            .unwrap();
        archive.write_all(
            br#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>Next slide</a:t></a:r></a:p></p:sld>"#,
        ).unwrap();
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn extracts_slide_paragraphs_in_order_and_decodes_xml_entities() {
        assert_eq!(
            extract(&fixture()).unwrap(),
            "Title\nFirst & second\n\nNext slide"
        );
    }

    #[test]
    fn file_content_dispatch_recognizes_pptx_archives() {
        assert_eq!(
            crate::memos_file_content::text_from_bytes(fixture()).unwrap(),
            "Title\nFirst & second\n\nNext slide"
        );
    }
}
