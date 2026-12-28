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
    let rows = sheet_rows(content);
    doc.add_worksheet("Sheet1", &rows)
        .context("adding worksheet")?;
    let bytes = doc.to_bytes().context("serializing xlsx")?;
    normalize_sheet_paths(bytes)
}

/// Markdown table rows, with the `|---|` separator dropped and inline emphasis
/// removed so a cell holds the value the person sees.
fn sheet_rows(content: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut prose: Vec<String> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('|') {
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|cell| plain(cell.trim()))
                .collect();
            if cells.iter().all(|cell| is_separator(cell)) {
                continue;
            }
            rows.push(cells);
        } else if !trimmed.starts_with("```") {
            prose.push(plain(trimmed));
        }
    }
    if rows.is_empty() {
        rows = prose.into_iter().map(|line| vec![line]).collect();
    }
    if rows.is_empty() {
        rows.push(vec![plain(content)]);
    }
    rows
}

fn is_separator(cell: &str) -> bool {
    let stripped = cell.trim_matches(':');
    stripped.len() >= 2 && stripped.chars().all(|c| c == '-')
}

fn plain(value: &str) -> String {
    value
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .trim()
        .to_string()
}

/// The writer names the sheet file `Sheet1.xml` while the workbook relationship
/// points at `sheet1.xml`, which leaves Excel an empty sheet. Rename the filled
/// part to the path the workbook actually references.
fn normalize_sheet_paths(bytes: Vec<u8>) -> Result<Vec<u8>> {
    use std::io::{Cursor, Read, Write};

    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        entries.push((file.name().to_string(), data));
    }

    let rels = entries
        .iter()
        .find(|(name, _)| name == "xl/_rels/workbook.xml.rels")
        .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
        .unwrap_or_default();
    let targets: Vec<String> = rels
        .split("Target=\"")
        .skip(1)
        .filter_map(|part| part.split('"').next())
        .filter(|target| target.starts_with("worksheets/"))
        .map(|target| format!("xl/{target}"))
        .collect();

    for target in targets {
        let lower = target.to_ascii_lowercase();
        let mut best: Option<(usize, usize)> = None;
        for (index, (name, data)) in entries.iter().enumerate() {
            if name.to_ascii_lowercase() != lower {
                continue;
            }
            let rows = data.windows(4).filter(|w| *w == b"<row").count();
            if best.map(|(_, best_rows)| rows > best_rows).unwrap_or(true) {
                best = Some((index, rows));
            }
        }
        let Some((keep, _)) = best else { continue };
        let payload = entries[keep].1.clone();
        entries.retain(|(name, _)| name.to_ascii_lowercase() != lower);
        entries.push((target, payload));
    }

    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &entries {
            writer.start_file(name, options)?;
            writer.write_all(data)?;
        }
        writer.finish()?;
    }
    Ok(buffer.into_inner())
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

/// Escapes a run for a PDF literal string.
///
/// The base fonts use WinAnsi, so a character is written as one byte; passing
/// UTF-8 through would render `—` as `â€"`.
fn pdf_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for character in s.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\u{2014}' | '\u{2013}' | '\u{2212}' => out.push('-'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201c}' | '\u{201d}' => out.push('"'),
            '\u{2026}' => out.push_str("..."),
            '\u{2022}' => out.push('-'),
            '\u{a0}' => out.push(' '),
            '\u{2192}' => out.push_str("->"),
            other if (other as u32) < 0x100 && (other as u32) >= 0x20 => {
                let byte = other as u8;
                if byte.is_ascii() {
                    out.push(other);
                } else {
                    out.push_str(&format!("\\{:03o}", byte));
                }
            }
            _ => out.push('?'),
        }
    }
    out
}

fn generate_pdf(content: &str) -> Result<Vec<u8>> {
    let lines = pdf_lines(content);
    let pages: Vec<&[String]> = lines.chunks(LINES_PER_PAGE).collect();
    let pages = if pages.is_empty() { vec![&[][..]] } else { pages };
    let font_id = 3 + pages.len() * 2;

    let mut objects: Vec<String> = Vec::new();
    let kids: Vec<String> = (0..pages.len())
        .map(|index| format!("{} 0 R", 3 + index * 2))
        .collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    for (index, page) in pages.iter().enumerate() {
        let content_id = 4 + index * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {content_id} 0 R /Resources << /Font << /F1 {font_id} 0 R >> >> >>"
        ));
        let stream = page_stream(page);
        objects.push(format!("<< /Length {} >>\nstream\n{}endstream", stream.len(), stream));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, body));
    }
    let xref_offset = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n", offsets.len() + 1));
    pdf.push_str("0000000000 65535 f \n");
    for offset in &offsets {
        pdf.push_str(&format!("{:010} 00000 n \n", offset));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        offsets.len() + 1,
        xref_offset
    ));
    Ok(pdf.into_bytes())
}

/// About 46 lines of 11pt text fit between the margins of a letter page.
const LINES_PER_PAGE: usize = 46;
const WRAP_WIDTH: usize = 92;

fn page_stream(lines: &[String]) -> String {
    let mut stream = String::from("BT\n/F1 11 Tf\n50 760 Td\n");
    let mut first = true;
    for line in lines {
        if !first {
            stream.push_str("0 -14 Td\n");
        }
        first = false;
        if line.is_empty() {
            continue;
        }
        stream.push_str(&format!("({}) Tj\n", pdf_escape(line)));
    }
    stream.push_str("ET\n");
    stream
}

/// Wrapped, emphasis-free lines, because a PDF text run does not wrap itself.
fn pdf_lines(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("axo-file path=") {
            continue;
        }
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        let text = if trimmed.starts_with('#') {
            plain(trimmed.trim_start_matches('#')).to_uppercase()
        } else {
            plain(trimmed.trim_start_matches(['-', '*', '+']).trim())
        };
        for chunk in wrap(&text, WRAP_WIDTH) {
            lines.push(chunk);
        }
    }
    lines
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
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

    fn entry(bytes: &[u8], wanted: &str) -> Option<String> {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
        let mut file = archive.by_name(wanted).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some(text)
    }

    #[test]
    fn the_sheet_the_workbook_references_holds_the_rows() {
        let content = "Here is the table:\n\n| Name | Price |\n|:---|---:|\n| **A** | 10 |\n| B | 20 |";
        let bytes = generate("phones.xlsx", content).expect("xlsx");
        let rels = entry(&bytes, "xl/_rels/workbook.xml.rels").expect("rels");
        let target = rels
            .split("Target=\"")
            .skip(1)
            .filter_map(|part| part.split('"').next())
            .find(|target| target.starts_with("worksheets/"))
            .expect("worksheet relationship");
        let sheet = entry(&bytes, &format!("xl/{target}")).expect("referenced sheet");
        assert_eq!(sheet.matches("<row").count(), 3, "{sheet}");
        assert!(sheet.contains(">Price<"), "{sheet}");
        assert!(!sheet.contains(":---"), "{sheet}");
    }

    #[test]
    fn a_long_document_spans_pages() {
        let body = (1..=120)
            .map(|index| format!("Paragraph {index} explains one part of the brief in a full sentence."))
            .collect::<Vec<_>>()
            .join("\n\n");
        let bytes = generate("long.pdf", &body).expect("pdf");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let pages = text.matches("/Type /Page ").count();
        assert!(pages >= 3, "only {pages} pages");
    }

    #[test]
    fn a_pdf_never_prints_the_file_instruction() {
        let content = "```\naxo-file path=a.pdf\n```\n# Title\n\nBody.";
        let bytes = generate("a.pdf", content).expect("pdf");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!text.contains("axo-file"), "{text}");
        assert!(text.contains("TITLE"), "{text}");
    }

    #[test]
    fn one_sheet_file_remains() {
        use std::io::Read;
        let bytes = generate("a.xlsx", "| A |\n| --- |\n| 1 |").expect("xlsx");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).expect("zip");
        let names: Vec<String> = (0..archive.len())
            .filter_map(|index| archive.by_index(index).ok().map(|file| file.name().to_string()))
            .collect();
        let sheets = names
            .iter()
            .filter(|name| name.to_ascii_lowercase().starts_with("xl/worksheets/"))
            .count();
        assert_eq!(sheets, 1, "{names:?}");
    }
}
