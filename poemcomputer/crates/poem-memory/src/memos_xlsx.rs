//! Bounded XLSX text extraction (cell values, preserving row order).
use quick_xml::events::Event;
use std::io::{Cursor, Read};

const MAX_ENTRY_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TOTAL_XML_BYTES: u64 = 32 * 1024 * 1024;

pub fn extract(bytes: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "invalid XLSX archive")?;
    let mut shared = Vec::new();
    if let Ok(f) = zip.by_name("xl/sharedStrings.xml") {
        if f.size() > MAX_ENTRY_BYTES {
            return Err("XLSX shared strings exceed 10 MiB".into());
        }
        f.take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut shared)
            .map_err(|_| "XLSX shared strings read failed")?;
        if shared.len() as u64 > MAX_ENTRY_BYTES {
            return Err("XLSX shared strings exceed 10 MiB".into());
        }
    }
    let shared = parse_text(&shared)?;
    let names = worksheet_names(&mut zip)?;
    if names.is_empty() {
        return Err("XLSX worksheet missing".into());
    }
    let mut out = Vec::new();
    let mut total_xml = 0u64;
    for n in names {
        let f = zip.by_name(&n).map_err(|_| "XLSX worksheet read failed")?;
        if f.size() > MAX_ENTRY_BYTES {
            return Err("XLSX worksheet exceeds 10 MiB".into());
        }
        total_xml = total_xml.saturating_add(f.size());
        if total_xml > MAX_TOTAL_XML_BYTES {
            return Err("XLSX XML exceeds 32 MiB".into());
        }
        let mut xml = Vec::new();
        f.take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut xml)
            .map_err(|_| "XLSX worksheet read failed")?;
        if xml.len() as u64 > MAX_ENTRY_BYTES {
            return Err("XLSX worksheet exceeds 10 MiB".into());
        }
        let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
        let mut cell = String::new();
        let mut typ = String::new();
        let mut reference = String::new();
        let mut in_v = false;
        let mut inline = false;
        let mut row = Vec::<String>::new();
        loop {
            match reader
                .read_event()
                .map_err(|_| "invalid XLSX worksheet XML")?
            {
                Event::Start(e) if e.local_name().as_ref() == b"c" => {
                    cell.clear();
                    typ.clear();
                    reference.clear();
                    for a in e.attributes().flatten() {
                        match a.key.local_name().as_ref() {
                            b"t" => {
                                typ = a
                                    .decode_and_unescape_value(reader.decoder())
                                    .unwrap_or_default()
                                    .into_owned()
                            }
                            b"r" => {
                                reference = a
                                    .decode_and_unescape_value(reader.decoder())
                                    .unwrap_or_default()
                                    .into_owned()
                            }
                            _ => {}
                        }
                    }
                }
                Event::Start(e) if e.local_name().as_ref() == b"is" => {
                    inline = true;
                }
                Event::Start(e)
                    if e.local_name().as_ref() == b"v"
                        || (e.local_name().as_ref() == b"t" && inline) =>
                {
                    in_v = true;
                }
                Event::Text(t) if in_v => {
                    cell.push_str(&t.decode().map_err(|_| "invalid XLSX text")?);
                }
                Event::End(e)
                    if e.local_name().as_ref() == b"v" || e.local_name().as_ref() == b"t" =>
                {
                    in_v = false;
                }
                Event::End(e) if e.local_name().as_ref() == b"is" => {
                    inline = false;
                }
                Event::End(e) if e.local_name().as_ref() == b"c" => {
                    let value = if typ == "s" {
                        cell.parse::<usize>()
                            .ok()
                            .and_then(|i| shared.get(i).cloned())
                            .unwrap_or(cell.clone())
                    } else {
                        cell.clone()
                    };
                    if let Some(column) = column_index(&reference) {
                        if column >= 16_384 {
                            return Err("XLSX column index exceeds limit".into());
                        }
                        row.resize(row.len().max(column + 1), String::new());
                        row[column] = value;
                    } else if !value.is_empty() {
                        row.push(value);
                    }
                }
                Event::End(e) if e.local_name().as_ref() == b"row" => {
                    if !row.is_empty() {
                        out.push(row.join("\t"));
                        row.clear();
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }
    if out.is_empty() {
        return Err("XLSX workbook contains no text".into());
    }
    Ok(out.join("\n"))
}

/// Resolve worksheet parts in the visible workbook order. ZIP entry order is
/// an implementation detail and often differs from the tab order in Excel.
fn worksheet_names(zip: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Result<Vec<String>, String> {
    let Some(workbook) = read_optional_entry(zip, "xl/workbook.xml", "XLSX workbook metadata")?
    else {
        return scan_worksheet_names(zip);
    };

    let mut ids = Vec::new();
    let mut reader = quick_xml::Reader::from_reader(workbook.as_slice());
    loop {
        match reader
            .read_event()
            .map_err(|_| "invalid XLSX workbook XML")?
        {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"sheet" => {
                for attr in e.attributes() {
                    let attr = attr.map_err(|_| "invalid XLSX sheet relationship")?;
                    if attr.key.as_ref() == b"r:id" {
                        ids.push(
                            attr.decode_and_unescape_value(reader.decoder())
                                .map_err(|_| "invalid XLSX sheet relationship")?
                                .into_owned(),
                        );
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if ids.is_empty() {
        return scan_worksheet_names(zip);
    }

    let Some(rels) = read_optional_entry(
        zip,
        "xl/_rels/workbook.xml.rels",
        "XLSX workbook relationships",
    )?
    else {
        return scan_worksheet_names(zip);
    };
    let mut targets = std::collections::BTreeMap::new();
    let mut reader = quick_xml::Reader::from_reader(rels.as_slice());
    loop {
        match reader
            .read_event()
            .map_err(|_| "invalid XLSX relationships XML")?
        {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Relationship" => {
                let mut id = None;
                let mut target = None;
                let mut rel_type = None;
                for attr in e.attributes() {
                    let attr = attr.map_err(|_| "invalid XLSX relationship")?;
                    let value = attr
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|_| "invalid XLSX relationship")?
                        .into_owned();
                    match attr.key.local_name().as_ref() {
                        b"Id" => id = Some(value),
                        b"Target" => target = Some(value),
                        b"Type" => rel_type = Some(value),
                        _ => {}
                    }
                }
                if rel_type
                    .as_deref()
                    .is_some_and(|kind| kind.ends_with("/worksheet"))
                {
                    if let (Some(id), Some(target)) = (id, target) {
                        targets.insert(id, target);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut result = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(target) = targets.get(&id) else {
            continue;
        };
        let path = normalize_workbook_target(target)?;
        if zip.file_names().any(|name| name == path) {
            result.push(path);
        }
    }
    if result.is_empty() {
        scan_worksheet_names(zip)
    } else {
        Ok(result)
    }
}

fn read_optional_entry(
    zip: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    label: &str,
) -> Result<Option<Vec<u8>>, String> {
    let file = match zip.by_name(name) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(_) => return Err(format!("{label} archive error")),
    };
    const LIMIT: u64 = 2 * 1024 * 1024;
    if file.size() > LIMIT {
        return Err(format!("{label} exceeds 2 MiB"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("{label} read failed"))?;
    if bytes.len() as u64 > LIMIT {
        return Err(format!("{label} exceeds 2 MiB"));
    }
    Ok(Some(bytes))
}

fn normalize_workbook_target(target: &str) -> Result<String, String> {
    if target.contains(':') || target.starts_with("//") || target.contains('\\') {
        return Err("invalid XLSX worksheet relationship target".into());
    }
    let joined = if target.starts_with('/') {
        target.trim_start_matches('/').to_owned()
    } else {
        format!("xl/{target}")
    };
    let mut parts = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("invalid XLSX worksheet relationship target".into());
                }
            }
            value => parts.push(value),
        }
    }
    let path = parts.join("/");
    if !path.starts_with("xl/worksheets/") || !path.ends_with(".xml") {
        return Err("invalid XLSX worksheet relationship target".into());
    }
    Ok(path)
}

fn scan_worksheet_names(zip: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Result<Vec<String>, String> {
    Ok((0..zip.len())
        .filter_map(|i| {
            let name = zip.by_index(i).ok()?.name().to_owned();
            (name.starts_with("xl/worksheets/")
                && name.ends_with(".xml")
                && !name.ends_with("/_rels/.rels"))
            .then_some(name)
        })
        .collect())
}
fn column_index(reference: &str) -> Option<usize> {
    let mut value = 0usize;
    let mut found = false;
    for byte in reference.bytes() {
        if !byte.is_ascii_alphabetic() {
            break;
        }
        found = true;
        value = value
            .checked_mul(26)?
            .checked_add((byte.to_ascii_uppercase() - b'A' + 1) as usize)?;
    }
    found.then_some(value.saturating_sub(1))
}
fn parse_text(xml: &[u8]) -> Result<Vec<String>, String> {
    if xml.is_empty() {
        return Ok(Vec::new());
    };
    let mut r = quick_xml::Reader::from_reader(xml);
    let mut out = Vec::new();
    let mut s = String::new();
    let mut in_t = false;
    loop {
        match r
            .read_event()
            .map_err(|_| "invalid XLSX shared strings XML")?
        {
            Event::Start(e) if e.local_name().as_ref() == b"t" => in_t = true,
            Event::Text(t) if in_t => s.push_str(&t.decode().map_err(|_| "invalid XLSX text")?),
            Event::End(e) if e.local_name().as_ref() == b"t" => in_t = false,
            Event::End(e) if e.local_name().as_ref() == b"si" => {
                out.push(s.clone());
                s.clear()
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn xlsx_fixture() -> Vec<u8> {
        let cursor = Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("xl/workbook.xml", options).unwrap();
        archive.write_all(br#"<workbook><sheets><sheet name="Data" sheetId="2" r:id="rId1"/></sheets></workbook>"#).unwrap();
        archive.start_file("xl/sharedStrings.xml", options).unwrap();
        archive.write_all(br#"<sst><si><t>Shared</t></si><si><r><t>rich </t></r><r><t>text</t></r></si></sst>"#).unwrap();
        archive
            .start_file("xl/worksheets/sheet2.xml", options)
            .unwrap();
        archive.write_all(br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="inlineStr"><is><t>Inline</t></is></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>42</v></c></row></sheetData></worksheet>"#).unwrap();
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn extracts_shared_and_inline_cells_with_row_and_column_separators() {
        assert_eq!(
            extract(&xlsx_fixture()).unwrap(),
            "Shared\t\tInline\nrich text\t42"
        );
    }

    #[test]
    fn xlsx_is_detected_by_file_content_dispatch() {
        assert_eq!(
            crate::memos_file_content::text_from_bytes(xlsx_fixture()).unwrap(),
            "Shared\t\tInline\nrich text\t42"
        );
    }

    #[test]
    fn worksheets_follow_workbook_tab_order_instead_of_zip_entry_order() {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // Deliberately write sheet2 before sheet1: workbook.xml declares the
        // opposite visible tab order.
        archive
            .start_file("xl/worksheets/sheet2.xml", options)
            .unwrap();
        archive.write_all(br#"<worksheet><sheetData><row><c r="A1" t="inlineStr"><is><t>Second tab</t></is></c></row></sheetData></worksheet>"#).unwrap();
        archive
            .start_file("xl/worksheets/sheet1.xml", options)
            .unwrap();
        archive.write_all(br#"<worksheet><sheetData><row><c r="A1" t="inlineStr"><is><t>First tab</t></is></c></row></sheetData></worksheet>"#).unwrap();
        archive
            .start_file("xl/_rels/workbook.xml.rels", options)
            .unwrap();
        archive.write_all(br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#).unwrap();
        archive.start_file("xl/workbook.xml", options).unwrap();
        archive.write_all(br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="First" sheetId="1" r:id="rId1"/><sheet name="Second" sheetId="2" r:id="rId2"/></sheets></workbook>"#).unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        assert_eq!(extract(&bytes).unwrap(), "First tab\nSecond tab");
    }

    #[test]
    fn column_reference_conversion_is_bounded_and_case_insensitive() {
        assert_eq!(column_index("A1"), Some(0));
        assert_eq!(column_index("aa17"), Some(26));
        assert_eq!(column_index("XFD1"), Some(16_383));
        assert_eq!(column_index(""), None);
    }
}
