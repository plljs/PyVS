//! Bounded DOCX footnote/endnote text and inline reference resolution.
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};
pub fn load(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
) -> Result<BTreeMap<(String, String), String>, String> {
    let mut notes = BTreeMap::new();
    for (kind, path) in [
        ("footnote", "word/footnotes.xml"),
        ("endnote", "word/endnotes.xml"),
    ] {
        let xml = match archive.by_name(path) {
            Ok(part) => {
                if part.size() > 2 * 1024 * 1024 {
                    return Err("DOCX notes exceed 2 MiB".into());
                }
                let mut xml = String::new();
                part.take(2 * 1024 * 1024 + 1)
                    .read_to_string(&mut xml)
                    .map_err(|_| "DOCX note read failed")?;
                if xml.len() > 2 * 1024 * 1024 {
                    return Err("DOCX notes exceed 2 MiB".into());
                }
                xml
            }
            Err(zip::result::ZipError::FileNotFound) => continue,
            Err(_) => return Err("DOCX note archive error".into()),
        };
        let mut reader = quick_xml::Reader::from_str(&xml);
        let mut current = None;
        let mut text = String::new();
        let mut in_text = false;
        loop {
            use quick_xml::events::Event;
            match reader.read_event().map_err(|_| "invalid DOCX note XML")? {
                Event::Start(event) if event.local_name().as_ref() == kind.as_bytes() => {
                    let mut id = None;
                    let mut separator = false;
                    for attribute in event.attributes() {
                        let attribute = attribute.map_err(|_| "invalid DOCX note attribute")?;
                        let value = attribute
                            .decode_and_unescape_value(reader.decoder())
                            .map_err(|_| "invalid DOCX note value")?;
                        match attribute.key.local_name().as_ref() {
                            b"id" => id = Some(value.into_owned()),
                            b"type" => separator = value != "normal",
                            _ => {}
                        }
                    }
                    current = if separator { None } else { id };
                    text.clear();
                }
                Event::Start(event) if event.local_name().as_ref() == b"t" => in_text = true,
                Event::End(event) if event.local_name().as_ref() == b"t" => in_text = false,
                Event::End(event) if event.local_name().as_ref() == b"p" => text.push('\n'),
                Event::End(event) if event.local_name().as_ref() == kind.as_bytes() => {
                    if let Some(id) = current.take() {
                        if notes
                            .insert((kind.into(), id), text.trim().to_owned())
                            .is_some()
                        {
                            return Err("duplicate DOCX note ID".into());
                        }
                    }
                }
                Event::Text(event) if current.is_some() && in_text => {
                    text.push_str(&event.decode().map_err(|_| "invalid DOCX note encoding")?)
                }
                Event::GeneralRef(event) if current.is_some() && in_text => {
                    let name = event.decode().map_err(|_| "invalid DOCX note entity")?;
                    text.push_str(
                        &quick_xml::escape::unescape(&format!("&{name};"))
                            .map_err(|_| "unsupported DOCX note entity")?,
                    );
                }
                Event::Empty(event) if current.is_some() => match event.local_name().as_ref() {
                    b"tab" => text.push('\t'),
                    b"br" | b"cr" => text.push('\n'),
                    _ => {}
                },
                Event::DocType(_) => return Err("DOCX note document type unsupported".into()),
                Event::Eof => break,
                _ => {}
            }
        }
    }
    Ok(notes)
}
pub fn reference(
    event: &quick_xml::events::BytesStart<'_>,
    notes: &BTreeMap<(String, String), String>,
) -> Result<String, String> {
    let kind = if event.local_name().as_ref() == b"footnoteReference" {
        "footnote"
    } else {
        "endnote"
    };
    for attribute in event.attributes() {
        let attribute = attribute.map_err(|_| "invalid DOCX note reference")?;
        if attribute.key.local_name().as_ref() == b"id" {
            let id = std::str::from_utf8(&attribute.value).map_err(|_| "invalid DOCX note ID")?;
            let text = notes
                .get(&(kind.into(), id.into()))
                .ok_or("DOCX referenced note missing")?;
            return Ok(format!(" [{kind} {id}: {text}] "));
        }
    }
    Err("DOCX note reference ID missing".into())
}
