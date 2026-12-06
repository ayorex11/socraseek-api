//! Text extraction. All of this is CPU-bound parsing of *untrusted* files, so callers run it in
//! `spawn_blocking`, and DOCX reading enforces hard limits against zip bombs.

use std::io::Read;

use anyhow::{anyhow, bail, Result};
use quick_xml::{events::Event, Reader};

use crate::domains::documents::models::FileKind;

const MAX_DOCX_ENTRY_BYTES: u64 = 30 * 1024 * 1024; // uncompressed size of word/document.xml
const MAX_DOCX_ENTRIES: usize = 2_000;

/// Text for PDF/DOCX. Images are OCR'd by the caller (needs the network).
pub fn extract_blocking(kind: FileKind, bytes: &[u8]) -> Result<String> {
    match kind {
        FileKind::Pdf => pdf_text(bytes),
        FileKind::Docx => docx_text(bytes),
        FileKind::Png | FileKind::Jpeg => bail!("images need OCR"),
    }
}

fn pdf_text(bytes: &[u8]) -> Result<String> {
    // pdf-extract can panic on malformed input; a bad file must fail the job, not the worker.
    let owned = bytes.to_vec();
    std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&owned))
        .map_err(|_| anyhow!("PDF parser crashed on this file"))?
        .map_err(|e| anyhow!("could not read PDF: {e}"))
}

fn docx_text(bytes: &[u8]) -> Result<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| anyhow!("not a valid DOCX: {e}"))?;
    if zip.len() > MAX_DOCX_ENTRIES {
        bail!("DOCX has too many entries");
    }
    let entry = zip
        .by_name("word/document.xml")
        .map_err(|_| anyhow!("DOCX has no word/document.xml"))?;
    if entry.size() > MAX_DOCX_ENTRY_BYTES {
        bail!("DOCX content is too large");
    }
    // `take` guards against a lying size header.
    let mut xml = Vec::new();
    entry.take(MAX_DOCX_ENTRY_BYTES + 1).read_to_end(&mut xml)?;
    if xml.len() as u64 > MAX_DOCX_ENTRY_BYTES {
        bail!("DOCX content is too large");
    }
    Ok(docx_xml_to_text(&xml))
}

/// DOCX -> plain text, one line per paragraph. Paragraphs styled "Heading N" are prefixed with
/// `#` so the generator can see the outline (topic structure) the author gave the document.
fn docx_xml_to_text(xml: &[u8]) -> String {
    let mut reader = Reader::from_reader(xml);
    let mut out = String::new();
    let mut in_text = false;
    let mut para_start = 0usize;
    let mut heading = false;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.name().as_ref() {
                b"w:t" => in_text = true,
                b"w:p" => {
                    para_start = out.len();
                    heading = false;
                }
                b"w:pStyle" => heading = is_heading_style(&e),
                _ => {}
            },
            Ok(Event::End(e)) => match e.name().as_ref() {
                b"w:t" => in_text = false,
                b"w:p" => {
                    if heading && out.len() > para_start {
                        out.insert_str(para_start, "# ");
                    }
                    heading = false;
                    out.push('\n');
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match e.name().as_ref() {
                b"w:tab" => out.push('\t'),
                b"w:pStyle" => heading = is_heading_style(&e),
                _ => {}
            },
            Ok(Event::Text(t)) if in_text => {
                if let Ok(s) = t.unescape() {
                    out.push_str(&s);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn is_heading_style(e: &quick_xml::events::BytesStart<'_>) -> bool {
    e.attributes().flatten().any(|a| {
        a.key.as_ref() == b"w:val" && {
            let v = String::from_utf8_lossy(&a.value).to_ascii_lowercase();
            v.starts_with("heading") || v == "title"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docx_xml_text() {
        let xml = br#"<w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t> world</w:t></w:r></w:p><w:p><w:r><w:t>Line 2 &amp; more</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(docx_xml_to_text(xml), "Hello world\nLine 2 & more\n");
    }

    #[test]
    fn docx_headings_are_marked() {
        let xml = br#"<w:document><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>2. Jurisdiction</w:t></w:r></w:p><w:p><w:r><w:t>Q: What?</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(docx_xml_to_text(xml), "# 2. Jurisdiction\nQ: What?\n");
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(extract_blocking(FileKind::Docx, b"PK\x03\x04garbage").is_err());
        assert!(extract_blocking(FileKind::Pdf, b"%PDF-1.4 garbage").is_err());
    }
}
