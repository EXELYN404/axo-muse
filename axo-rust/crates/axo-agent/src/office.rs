//! Turning markdown-ish text into real office documents.

use std::io::Cursor;

use anyhow::{Context, Result};
use office_sdk::pptx::PptxDocument;
use office_sdk::xlsx::XlsxDocument;
use office_sdk::OfficeDocument;

use quick_xml::escape;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

pub fn generate(path: &str, content: &str) -> Option<Vec<u8>> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let bytes = match ext.as_str() {
        "docx" => generate_docx(content).ok()?,
        "xlsx" => generate_xlsx(content).ok()?,
        "pptx" => generate_pptx(content).ok()?,
        "pdf" => generate_pdf(content).ok()?,
        _ => return None,
    };
    Some(bytes)
}

fn xml_escape(s: &str) -> String {
    escape::escape(s).into_owned()
}

fn generate_docx(content: &str) -> Result<Vec<u8>> {
    let mut body = String::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() {
            body.push_str("<w:p/>");
            continue;
        }
        if t.starts_with('#') {
            let text = t.trim_start_matches('#').trim();
            body.push_str(&format!(
                "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                xml_escape(text)
            ));
        } else if t.starts_with("```") {
            // skip fence markers
        } else {
            body.push_str(&format!(
                "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                xml_escape(t)
            ));
        }
    }
    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>{}</w:body>
</w:document>"#,
        body
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    let opts = SimpleFileOptions::default();
    writer.start_file("[Content_Types].xml", opts)?;
    std::io::Write::write_all(&mut writer, content_types.as_bytes())?;
    writer.start_file("_rels/.rels", opts)?;
    std::io::Write::write_all(&mut writer, rels.as_bytes())?;
    writer.start_file("word/document.xml", opts)?;
    std::io::Write::write_all(&mut writer, document_xml.as_bytes())?;
    let cursor = writer.finish()?;
    Ok(cursor.into_inner())
}

fn generate_xlsx(content: &str) -> Result<Vec<u8>> {
    let mut doc = XlsxDocument::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains('|') {
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect();
            rows.push(cells);
        } else {
            rows.push(vec![trimmed.to_string()]);
        }
    }
    if rows.is_empty() {
        rows.push(vec![content.to_string()]);
    }
    doc.add_worksheet("Sheet1", &rows)
        .context("adding worksheet")?;
    doc.to_bytes().context("serializing xlsx")
}

fn generate_pptx(content: &str) -> Result<Vec<u8>> {
    let mut doc = PptxDocument::new();
    let mut title = "Slide";
    let mut bullets: Vec<String> = Vec::new();
    let mut first = true;
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('#') {
            if !first {
                let refs: Vec<&str> = bullets.iter().map(|s| s.as_str()).collect();
                doc.add_slide(title, &refs).context("adding slide")?;
                bullets.clear();
            }
            first = false;
            title = t.trim_start_matches('#').trim();
            if title.is_empty() {
                title = "Slide";
            }
        } else {
            let item = t.trim_start_matches(&['-', '*', '+'][..]).trim().to_string();
            if !item.is_empty() {
                bullets.push(item);
            }
            if first {
                first = false;
            }
        }
    }
    if first {
        let refs: Vec<&str> = content
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        doc.add_slide("Slide", &refs).context("adding slide")?;
    } else {
        let refs: Vec<&str> = bullets.iter().map(|s| s.as_str()).collect();
        doc.add_slide(title, &refs).context("adding slide")?;
    }
    doc.to_bytes().context("serializing pptx")
}

fn pdf_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn generate_pdf(content: &str) -> Result<Vec<u8>> {
    // Minimal valid PDF with Helvetica text.
    let mut stream = String::new();
    stream.push_str("BT\n/F1 11 Tf\n50 760 Td\n");
    let mut first = true;
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() {
            stream.push_str("0 -14 Td\n");
            continue;
        }
        let text = if t.starts_with('#') {
            t.trim_start_matches('#').trim()
        } else {
            t
        };
        if !first {
            stream.push_str("0 -14 Td\n");
        }
        first = false;
        stream.push_str(&format!("({}) Tj\n", pdf_escape(text)));
    }
    stream.push_str("ET\n");
    let stream_bytes = stream.as_bytes();
    let len = stream_bytes.len();

    let mut pdf = String::new();
    pdf.push_str("%PDF-1.4\n");
    let mut offsets = Vec::new();
    // Reset
    pdf = String::from("%PDF-1.4\n");
    offsets.clear();

    // Object 1: Catalog
    offsets.push(pdf.len());
    pdf.push_str("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    // Object 2: Pages
    offsets.push(pdf.len());
    pdf.push_str("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    // Object 3: Page
    offsets.push(pdf.len());
    pdf.push_str("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n");
    // Object 4: Content
    offsets.push(pdf.len());
    pdf.push_str(&format!("4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n", len, stream));
    // Object 5: Font
    offsets.push(pdf.len());
    pdf.push_str("5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n");

    let xref_offset = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n", offsets.len() + 1));
    pdf.push_str("0000000000 65535 f \n");
    for off in &offsets {
        pdf.push_str(&format!("{:010} 00000 n \n", off));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        offsets.len() + 1,
        xref_offset
    ));
    Ok(pdf.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generates_all_formats() {
        for (path, content) in [
            ("a.docx", "# Title\n\nHello world"),
            ("b.xlsx", "A|B\n1|2"),
            ("c.pptx", "# Slide 1\n- point"),
            ("d.pdf", "# Title\n\nBody text"),
        ] {
            let bytes = generate(path, content).expect(path);
            assert!(bytes.len() > 50, "{} too small", path);
        }
        assert!(generate("x.txt", "hi").is_none());
    }
}
