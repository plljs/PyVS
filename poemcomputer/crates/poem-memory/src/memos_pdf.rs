//! Native PDF text extraction; image-only documents require an OCR adapter.
pub fn extract(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > 10 * 1024 * 1024 {
        return Err("PDF input exceeds 10 MiB".into());
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err("invalid PDF signature".into());
    }
    let pages = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(bytes))
        .map_err(|_| "PDF parser panicked")?
        .map_err(|_| "PDF text extraction failed")?;
    if pages.len() > 5000 {
        return Err("PDF exceeds 5000 pages".into());
    }
    let mut text = String::new();
    for page in pages {
        if text.len().saturating_add(page.len()).saturating_add(1) > 10 * 1024 * 1024 {
            return Err("PDF extracted text exceeds 10 MiB".into());
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&page);
    }
    if text.trim().is_empty() {
        return Err("PDF has no extractable text; OCR is required".into());
    }
    Ok(text)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_text_pages_and_invalid_pdf() {
        let bytes = include_bytes!("../tests/fixtures/text.pdf");
        let text = extract(bytes).unwrap();
        assert!(text.contains("First page tea"));
        assert!(text.contains("Second page coffee"));
        assert!(text.find("First page tea") < text.find("Second page coffee"));
        assert!(extract(b"%PDF-invalid").is_err());
        assert!(extract(b"not a pdf").is_err());
    }
}
#[cfg(test)]
mod empty_tests {
    use super::*;
    #[test]
    fn empty_pdf_reports_ocr_requirement_and_decoder_routes_pdf() {
        assert!(
            extract(include_bytes!("../tests/fixtures/empty.pdf"))
                .unwrap_err()
                .contains("OCR")
        );
        let text = crate::memos_file_content::text_from_bytes(
            include_bytes!("../tests/fixtures/text.pdf").to_vec(),
        )
        .unwrap();
        assert!(text.contains("First page tea"));
    }
}
