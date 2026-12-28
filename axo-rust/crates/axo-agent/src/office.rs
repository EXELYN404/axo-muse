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

// ---------------------------------------------------------------------------
// Markdown blocks and inline runs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Block {
    Heading(usize, String),
    Paragraph(String),
    Bullet { depth: usize, text: String },
    Numbered { depth: usize, marker: String, text: String },
    Quote(String),
    Code(Vec<String>),
    Table { header: Vec<String>, rows: Vec<Vec<String>> },
    Rule,
}

#[derive(Debug, Clone)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
}

impl Run {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
        }
    }
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return false;
    }
    let cells: Vec<&str> = trimmed.trim_matches('|').split('|').map(|c| c.trim()).collect();
    !cells.is_empty() && cells.iter().all(|cell| is_separator(cell))
}

fn split_table_row(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// Finds the byte index just past a markdown link `[label](url)`, returning
/// the label and the end offset. Returns `None` when the text is not a link.
fn link_at(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let mut index = start + 1;
    let mut label = String::new();
    while index < chars.len() && chars[index] != ']' {
        label.push(chars[index]);
        index += 1;
    }
    if chars.get(index) != Some(&']') || chars.get(index + 1) != Some(&'(') {
        return None;
    }
    index += 2;
    let mut url = String::new();
    while index < chars.len() && chars[index] != ')' {
        url.push(chars[index]);
        index += 1;
    }
    if chars.get(index) != Some(&')') {
        return None;
    }
    let label = label.trim().to_string();
    let url = url.trim().to_string();
    let text = if label.is_empty() {
        url
    } else if url.is_empty() || label == url {
        label
    } else {
        label
    };
    Some((text, index + 1))
}

/// Splits a line into styled runs: bold (`**`), italic (`*`), inline code
/// (backticks) and links (kept as their readable label).
fn inline_runs(input: &str) -> Vec<Run> {
    let chars: Vec<char> = input.chars().collect();
    let mut runs: Vec<Run> = Vec::new();
    let mut bold = false;
    let mut italic = false;
    let mut index = 0;
    let mut buffer = String::new();

    let flush = |runs: &mut Vec<Run>, buffer: &mut String, bold: bool, italic: bool| {
        if buffer.is_empty() {
            return;
        }
        let mut run = Run::new(std::mem::take(buffer));
        run.bold = bold;
        run.italic = italic;
        runs.push(run);
    };

    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && index + 1 < chars.len() {
            buffer.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '`' {
            let mut end = index + 1;
            let mut code = String::new();
            while end < chars.len() && chars[end] != '`' {
                code.push(chars[end]);
                end += 1;
            }
            if end < chars.len() {
                if !code.is_empty() {
                    flush(&mut runs, &mut buffer, bold, italic);
                    let mut run = Run::new(code);
                    run.bold = bold;
                    run.italic = italic;
                    run.code = true;
                    runs.push(run);
                }
                index = end + 1;
                continue;
            }
        }
        if ch == '*' {
            if chars.get(index + 1) == Some(&'*') {
                // Bold toggle. A `***` combination is handled as bold + italic.
                let triple = chars.get(index + 2) == Some(&'*');
                flush(&mut runs, &mut buffer, bold, italic);
                if triple {
                    bold = !bold;
                    italic = !italic;
                    index += 3;
                } else {
                    bold = !bold;
                    index += 2;
                }
                continue;
            }
            flush(&mut runs, &mut buffer, bold, italic);
            italic = !italic;
            index += 1;
            continue;
        }
        if ch == '[' {
            if let Some((label, end)) = link_at(&chars, index) {
                buffer.push_str(&label);
                index = end;
                continue;
            }
        }
        buffer.push(ch);
        index += 1;
    }
    flush(&mut runs, &mut buffer, bold, italic);
    if runs.is_empty() {
        runs.push(Run::new(""));
    }
    runs
}

fn plain_inline(input: &str) -> String {
    inline_runs(input)
        .iter()
        .map(|run| run.text.as_str())
        .collect::<String>()
        .trim()
        .to_string()
}

fn plain(value: &str) -> String {
    plain_inline(value)
}

fn is_separator(cell: &str) -> bool {
    let stripped = cell.trim_matches(':').trim();
    stripped.len() >= 2 && stripped.chars().all(|c| c == '-')
}

fn strip_heading_marks(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim().to_string();
    Some((hashes, text))
}

fn list_marker(line: &str) -> Option<(usize, bool, String, String)> {
    let leading = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
    let depth = leading / 2;
    let trimmed = line.trim_start();
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return Some((depth, false, "•".to_string(), rest.trim().to_string()));
        }
    }
    let mut digits = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.peek() {
        if ch.is_ascii_digit() {
            digits.push(*ch);
            chars.next();
        } else {
            break;
        }
    }
    if !digits.is_empty() {
        let rest: String = chars.collect();
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((depth, true, format!("{digits}."), rest.trim().to_string()));
        }
    }
    None
}

fn parse_blocks(content: &str) -> Vec<Block> {
    let lines: Vec<&str> = content.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let raw = lines[index];
        let trimmed = raw.trim();

        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.contains("axo-file path=") && !trimmed.starts_with('|') {
            index += 1;
            continue;
        }

        // Fenced code block.
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = &trimmed[..3];
            index += 1;
            let mut code: Vec<String> = Vec::new();
            while index < lines.len() && !lines[index].trim().starts_with(fence) {
                if !lines[index].contains("axo-file path=") {
                    code.push(lines[index].trim_end().to_string());
                }
                index += 1;
            }
            if index < lines.len() {
                index += 1;
            }
            if !code.is_empty() {
                blocks.push(Block::Code(code));
            }
            continue;
        }

        // GitHub-flavoured markdown table.
        if trimmed.starts_with('|')
            && index + 1 < lines.len()
            && is_table_separator(lines[index + 1])
        {
            let header = split_table_row(raw);
            index += 2;
            let mut rows: Vec<Vec<String>> = Vec::new();
            while index < lines.len() && lines[index].trim().starts_with('|') {
                let cells = split_table_row(lines[index]);
                if cells.iter().all(|cell| is_separator(cell)) {
                    index += 1;
                    continue;
                }
                let mut cells = cells;
                while cells.len() < header.len() {
                    cells.push(String::new());
                }
                cells.truncate(header.len());
                rows.push(cells);
                index += 1;
            }
            blocks.push(Block::Table { header, rows });
            continue;
        }

        if let Some((level, text)) = strip_heading_marks(raw) {
            if !text.is_empty() {
                blocks.push(Block::Heading(level, text));
            }
            index += 1;
            continue;
        }

        // Horizontal rule.
        let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() >= 3
            && (compact.chars().all(|c| c == '-')
                || compact.chars().all(|c| c == '*')
                || compact.chars().all(|c| c == '_'))
        {
            blocks.push(Block::Rule);
            index += 1;
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix('>') {
            let text = rest.trim().to_string();
            if let Some(Block::Quote(previous)) = blocks.last_mut() {
                if !text.is_empty() {
                    if !previous.is_empty() {
                        previous.push(' ');
                    }
                    previous.push_str(&text);
                }
            } else if !text.is_empty() {
                blocks.push(Block::Quote(text));
            }
            index += 1;
            continue;
        }

        if let Some((depth, numbered, marker, text)) = list_marker(raw) {
            if !text.is_empty() {
                if numbered {
                    blocks.push(Block::Numbered { depth, marker, text });
                } else {
                    blocks.push(Block::Bullet { depth, text });
                }
            }
            index += 1;
            continue;
        }

        // Paragraph: collect consecutive plain lines into one block.
        let mut text = trimmed.to_string();
        index += 1;
        while index < lines.len() {
            let next = lines[index];
            let next_trimmed = next.trim();
            if next_trimmed.is_empty()
                || next_trimmed.starts_with('|')
                || next_trimmed.starts_with("```")
                || next_trimmed.starts_with("~~~")
                || next_trimmed.starts_with('>')
                || strip_heading_marks(next).is_some()
                || list_marker(next).is_some()
            {
                break;
            }
            let next_compact: String = next_trimmed.chars().filter(|c| !c.is_whitespace()).collect();
            if next_compact.len() >= 3
                && (next_compact.chars().all(|c| c == '-')
                    || next_compact.chars().all(|c| c == '*')
                    || next_compact.chars().all(|c| c == '_'))
            {
                break;
            }
            text.push(' ');
            text.push_str(next_trimmed);
            index += 1;
        }
        blocks.push(Block::Paragraph(text));
    }
    blocks
}

// ---------------------------------------------------------------------------
// DOCX
// ---------------------------------------------------------------------------

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn docx_run(run: &Run) -> String {
    if run.text.is_empty() {
        return String::new();
    }
    let mut props = String::new();
    if run.code {
        props.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
    }
    if run.bold {
        props.push_str("<w:b/><w:bCs/>");
    }
    if run.italic {
        props.push_str("<w:i/><w:iCs/>");
    }
    if run.code {
        props.push_str("<w:sz w:val=\"19\"/><w:szCs w:val=\"19\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"EEF2F7\"/>");
    }
    let rpr = if props.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{props}</w:rPr>")
    };
    format!(
        "<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r>",
        xml_escape(&run.text)
    )
}

fn docx_runs(input: &str, force_bold: bool, force_italic: bool) -> String {
    let mut out = String::new();
    for mut run in inline_runs(input) {
        if force_bold {
            run.bold = true;
        }
        if force_italic {
            run.italic = true;
        }
        out.push_str(&docx_run(&run));
    }
    out
}

fn docx_paragraph(style: Option<&str>, props: &str, runs_xml: &str) -> String {
    let style_xml = style
        .map(|value| format!("<w:pStyle w:val=\"{value}\"/>"))
        .unwrap_or_default();
    let ppr = if style_xml.is_empty() && props.is_empty() {
        String::new()
    } else {
        format!("<w:pPr>{style_xml}{props}</w:pPr>")
    };
    format!("<w:p>{ppr}{runs_xml}</w:p>")
}

fn docx_cell(content: &str, width: u32, header: bool) -> String {
    let fill = if header {
        "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"E8EEF9\"/>"
    } else {
        ""
    };
    let runs = docx_runs(content, header, false);
    let paragraph = docx_paragraph(Some("TableText"), "", &runs);
    format!(
        "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>{fill}<w:vAlign w:val=\"center\"/></w:tcPr>{paragraph}</w:tc>"
    )
}

fn docx_table(header: &[String], rows: &[Vec<String>]) -> String {
    let columns = header.len().max(1) as u32;
    let total_width = 9000u32;
    let width = total_width / columns;
    let borders = "<w:tblBorders>\
        <w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
        <w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
        <w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
        <w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
        <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
        <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
      </w:tblBorders>";
    let cell_margins = "<w:tblCellMar>\
        <w:top w:w=\"80\" w:type=\"dxa\"/><w:left w:w=\"120\" w:type=\"dxa\"/>\
        <w:bottom w:w=\"80\" w:type=\"dxa\"/><w:right w:w=\"120\" w:type=\"dxa\"/>\
      </w:tblCellMar>";
    let grid: String = (0..columns)
        .map(|_| format!("<w:gridCol w:w=\"{width}\"/>"))
        .collect();
    let mut xml = format!(
        "<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/>{borders}{cell_margins}</w:tblPr><w:tblGrid>{grid}</w:tblGrid>"
    );
    let mut header_row = String::from("<w:tr><w:trPr><w:tblHeader/></w:trPr>");
    for cell in header {
        header_row.push_str(&docx_cell(cell, width, true));
    }
    header_row.push_str("</w:tr>");
    xml.push_str(&header_row);
    for row in rows {
        xml.push_str("<w:tr>");
        for index in 0..columns as usize {
            let cell = row.get(index).map(|value| value.as_str()).unwrap_or("");
            xml.push_str(&docx_cell(cell, width, false));
        }
        xml.push_str("</w:tr>");
    }
    xml.push_str("</w:tbl>");
    // A small spacer keeps the next paragraph off the table border.
    xml.push_str("<w:p><w:pPr><w:spacing w:after=\"80\"/></w:pPr></w:p>");
    xml
}

fn docx_body(content: &str) -> String {
    let blocks = parse_blocks(content);
    let mut body = String::new();
    let mut first_block = true;
    for block in blocks {
        match block {
            Block::Heading(level, text) => {
                let style = if level == 1 && first_block {
                    "Title"
                } else {
                    match level {
                        1 => "Heading1",
                        2 => "Heading2",
                        3 => "Heading3",
                        _ => "Heading4",
                    }
                };
                body.push_str(&docx_paragraph(
                    Some(style),
                    "",
                    &docx_runs(&text, false, false),
                ));
            }
            Block::Paragraph(text) => {
                body.push_str(&docx_paragraph(Some("Normal"), "", &docx_runs(&text, false, false)));
            }
            Block::Bullet { depth, text } => {
                let left = 720 + (depth as u32) * 360;
                let props = format!(
                    "<w:ind w:left=\"{left}\" w:hanging=\"360\"/><w:spacing w:after=\"60\" w:line=\"264\" w:lineRule=\"auto\"/>"
                );
                let inline = docx_runs(&text, false, false);
                body.push_str(&docx_paragraph(
                    Some("ListParagraph"),
                    &props,
                    &format!("<w:r><w:t xml:space=\"preserve\">• </w:t></w:r>{inline}"),
                ));
            }
            Block::Numbered { depth, marker, text } => {
                let left = 720 + (depth as u32) * 360;
                let props = format!(
                    "<w:ind w:left=\"{left}\" w:hanging=\"360\"/><w:spacing w:after=\"60\" w:line=\"264\" w:lineRule=\"auto\"/>"
                );
                let inline = docx_runs(&text, false, false);
                body.push_str(&docx_paragraph(
                    Some("ListParagraph"),
                    &props,
                    &format!(
                        "<w:r><w:t xml:space=\"preserve\">{} </w:t></w:r>{inline}",
                        xml_escape(&marker)
                    ),
                ));
            }
            Block::Quote(text) => {
                let props = "<w:ind w:left=\"360\" w:right=\"240\"/><w:spacing w:before=\"80\" w:after=\"140\"/><w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"10\" w:color=\"94A3B8\"/></w:pBdr>";
                body.push_str(&docx_paragraph(
                    Some("Quote"),
                    props,
                    &docx_runs(&text, false, true),
                ));
            }
            Block::Code(lines) => {
                for line in lines {
                    let content = if line.is_empty() { " " } else { &line };
                    let run = format!(
                        "<w:r><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/><w:color w:val=\"1E293B\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                        xml_escape(content)
                    );
                    body.push_str(&docx_paragraph(Some("CodeBlock"), "", &run));
                }
            }
            Block::Table { header, rows } => {
                body.push_str(&docx_table(&header, &rows));
            }
            Block::Rule => {
                body.push_str("<w:p><w:pPr><w:spacing w:before=\"80\" w:after=\"140\"/><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"CBD5E1\"/></w:pBdr></w:pPr></w:p>");
            }
        }
        first_block = false;
    }
    if body.is_empty() {
        body.push_str("<w:p/>");
    }
    body.push_str("<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr>");
    body
}

fn docx_styles() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{W_NS}">
  <w:docDefaults>
    <w:rPrDefault><w:rPr>
      <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/>
      <w:color w:val="1F2937"/><w:sz w:val="22"/><w:szCs w:val="22"/>
    </w:rPr></w:rPrDefault>
    <w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>
    <w:pPr><w:spacing w:before="0" w:after="260"/><w:pBdr><w:bottom w:val="single" w:sz="12" w:space="8" w:color="2563EB"/></w:pBdr></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="0F172A"/><w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>
    <w:pPr><w:keepNext/><w:spacing w:before="300" w:after="120"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="0F172A"/><w:sz w:val="36"/><w:szCs w:val="36"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>
    <w:pPr><w:keepNext/><w:spacing w:before="240" w:after="100"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="1D4ED8"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>
    <w:pPr><w:keepNext/><w:spacing w:before="180" w:after="80"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="334155"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading4">
    <w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>
    <w:pPr><w:keepNext/><w:spacing w:before="140" w:after="60"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="475569"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="ListParagraph">
    <w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:qFormat/>
    <w:pPr><w:spacing w:after="60" w:line="264" w:lineRule="auto"/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Quote">
    <w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:spacing w:before="80" w:after="140"/><w:ind w:left="360" w:right="240"/></w:pPr>
    <w:rPr><w:i/><w:iCs/><w:color w:val="475569"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="CodeBlock">
    <w:name w:val="Code Block"/><w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="240" w:right="240"/><w:shd w:val="clear" w:color="auto" w:fill="F3F4F6"/></w:pPr>
    <w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="18"/><w:szCs w:val="18"/><w:color w:val="1E293B"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="TableText">
    <w:name w:val="Table Text"/><w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="20" w:after="20" w:line="240" w:lineRule="auto"/></w:pPr>
    <w:rPr><w:sz w:val="19"/><w:szCs w:val="19"/></w:rPr>
  </w:style>
</w:styles>"#
    )
}

fn generate_docx(content: &str) -> Result<Vec<u8>> {
    let body = docx_body(content);
    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W_NS}">
  <w:body>{body}</w:body>
</w:document>"#
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
    let document_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();
    for (name, data) in [
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", rels),
        ("word/document.xml", document_xml.as_str()),
        ("word/_rels/document.xml.rels", document_rels),
        ("word/styles.xml", docx_styles().as_str()),
    ] {
        writer.start_file(name, opts)?;
        std::io::Write::write_all(&mut writer, data.as_bytes())?;
    }
    let cursor = writer.finish()?;
    Ok(cursor.into_inner())
}

// ---------------------------------------------------------------------------
// XLSX
// ---------------------------------------------------------------------------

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
            let mut cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|cell| plain(cell.trim()))
                .collect();
            if cells.iter().all(|cell| is_separator(cell)) {
                continue;
            }
            if rows.iter().any(|existing| existing.len() > 0) {
                let width = rows[0].len().max(cells.len());
                while cells.len() < width {
                    cells.push(String::new());
                }
                cells.truncate(width);
            }
            rows.push(cells);
        } else if !trimmed.starts_with("```") && !trimmed.contains("axo-file path=") {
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
        let source: Vec<String> = entries
            .iter()
            .filter(|(name, _)| name.to_ascii_lowercase() == lower && name != &target)
            .map(|(name, _)| name.clone())
            .collect();
        for original in source {
            let Some((_, data)) = entries.iter().find(|(name, _)| name == &original).cloned() else {
                continue;
            };
            entries.retain(|(name, _)| name != &original && name != &target);
            entries.push((target.clone(), data));
        }
    }
    // Keep only one worksheet when the writer emitted duplicates with different case.
    let mut seen: Vec<String> = Vec::new();
    for (name, _) in &entries {
        if name.to_ascii_lowercase().starts_with("xl/worksheets/") {
            if seen.iter().any(|existing| existing == name) {
                continue;
            }
            seen.push(name.clone());
        }
    }
    if seen.len() > 1 {
        let mut best: Option<(String, usize)> = None;
        for name in &seen {
            if let Some((_, data)) = entries.iter().find(|(entry, _)| entry == name) {
                let rows = data.windows(4).filter(|w| *w == b"<row").count();
                if best
                    .as_ref()
                    .map(|(_, best_rows)| rows > *best_rows)
                    .unwrap_or(true)
                {
                    best = Some((name.clone(), rows));
                }
            }
        }
        if let Some((keep, _)) = best {
            let keep_lower = keep.to_ascii_lowercase();
            let payload = entries
                .iter()
                .find(|(name, _)| name == &keep)
                .map(|(_, data)| data.clone())
                .unwrap_or_default();
            entries.retain(|(name, _)| {
                !name.to_ascii_lowercase().starts_with("xl/worksheets/")
                    || name.to_ascii_lowercase() == keep_lower
            });
            entries.push((keep, payload));
        }
    }

    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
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

// ---------------------------------------------------------------------------
// PPTX
// ---------------------------------------------------------------------------

fn pptx_items(lines: &[String]) -> Vec<String> {
    let mut items = Vec::new();
    let mut in_code = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if trimmed.is_empty() || trimmed.contains("axo-file path=") {
            continue;
        }
        if trimmed.starts_with('|') {
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|cell| plain(cell.trim()))
                .collect();
            if !cells.is_empty() && !cells.iter().all(|cell| is_separator(cell)) {
                items.push(cells.join(" · "));
            }
            continue;
        }
        if trimmed.starts_with("---") || trimmed.starts_with("***") {
            continue;
        }
        let mut text = trimmed.to_string();
        if let Some(rest) = text.strip_prefix('>') {
            text = rest.trim().to_string();
        }
        if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")).or_else(|| text.strip_prefix("+ ")) {
            text = rest.trim().to_string();
        }
        if let Some((_, _, _, rest)) = list_marker(&text) {
            text = rest;
        }
        if in_code {
            text = format!("`{text}`");
        }
        let cleaned = plain(&text);
        if !cleaned.is_empty() {
            items.push(cleaned);
        }
    }
    items
}

fn generate_pptx(content: &str) -> Result<Vec<u8>> {
    let mut doc = PptxDocument::new();
    let mut slides: Vec<(String, Vec<String>)> = Vec::new();
    let mut title: Option<String> = None;
    let mut lines: Vec<String> = Vec::new();

    let flush = |slides: &mut Vec<(String, Vec<String>)>, title: &mut Option<String>, lines: &mut Vec<String>| {
        let items = pptx_items(lines);
        lines.clear();
        let Some(current) = title.take() else {
            return;
        };
        if items.is_empty() {
            slides.push((current, Vec::new()));
            return;
        }
        let chunks: Vec<&[String]> = items.chunks(6).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let heading = if index == 0 {
                current.clone()
            } else {
                format!("{current} (lanjutan {})", index + 1)
            };
            slides.push((heading, chunk.iter().cloned().collect()));
        }
    };

    for raw in content.lines() {
        if let Some((_, text)) = strip_heading_marks(raw) {
            flush(&mut slides, &mut title, &mut lines);
            title = Some(if text.is_empty() { "Slide".to_string() } else { text });
        } else {
            lines.push(raw.to_string());
        }
    }
    flush(&mut slides, &mut title, &mut lines);

    if slides.is_empty() {
        let items = pptx_items(&content.lines().map(|line| line.to_string()).collect::<Vec<_>>());
        slides.push(("Slide".to_string(), items));
    }
    let prepared: Vec<(String, Vec<String>)> = slides
        .into_iter()
        .map(|(heading, items)| (plain(&heading), items.into_iter().map(|item| plain(&item)).collect()))
        .collect();
    for (heading, items) in &prepared {
        let refs: Vec<&str> = items.iter().map(|item| item.as_str()).collect();
        doc.add_slide(heading, &refs).context("adding slide")?;
    }
    let base = doc.to_bytes().context("serializing pptx")?;
    rewrite_pptx_slides(base, &prepared)
}

fn pptx_slide_xml(title: &str, items: &[String], position: usize, total: usize) -> String {
    let title_size = if title.chars().count() > 42 { 3600 } else { 4600 };
    let body_size = match items.len() {
        0 => 3000,
        1..=3 => 3000,
        4 => 2800,
        _ => 2400,
    };
    let mut body = String::new();
    for item in items {
        let text = format!("• {item}");
        body.push_str(&format!(
            "<a:p><a:pPr algn=\"l\"><a:lnSpc><a:spcPct val=\"112000\"/></a:lnSpc><a:spcAft><a:spcPts val=\"900\"/></a:spcAft></a:pPr>\
             <a:r><a:rPr lang=\"id-ID\" sz=\"{body_size}\" dirty=\"0\"><a:solidFill><a:srgbClr val=\"334155\"/></a:solidFill><a:latin typeface=\"Calibri\"/></a:rPr>\
             <a:t>{}</a:t></a:r></a:p>",
            xml_escape(&text)
        ));
    }
    if body.is_empty() {
        body.push_str("<a:p><a:endParaRPr lang=\"id-ID\"/></a:p>");
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>
    <p:spTree>
      <p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
      <p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="838200" y="457200"/><a:ext cx="10515600" cy="1050000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr>
        <p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="b"><a:normAutofit/></a:bodyPr><a:lstStyle/>
          <a:p><a:pPr algn="l"/><a:r><a:rPr lang="id-ID" sz="{title_size}" b="1" dirty="0"><a:solidFill><a:srgbClr val="0F172A"/></a:solidFill><a:latin typeface="Calibri"/></a:rPr><a:t>{title}</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Accent"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="838200" y="1600000"/><a:ext cx="1600000" cy="64008"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="2563EB"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="4" name="Body"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="838200" y="1890000"/><a:ext cx="10515600" cy="4140000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr>
        <p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="5" name="Page"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="838200" y="6350000"/><a:ext cx="10400000" cy="300000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr>
        <p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"/><a:lstStyle/>
          <a:p><a:pPr algn="r"/><a:r><a:rPr lang="id-ID" sz="1000" dirty="0"><a:solidFill><a:srgbClr val="94A3B8"/></a:solidFill><a:latin typeface="Calibri"/></a:rPr><a:t>{position} / {total}</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
  <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>
</p:sld>"#,
        title = xml_escape(title),
        body = body,
        title_size = title_size,
        position = position,
        total = total
    )
}

/// The base writer leaves placeholder shapes without geometry, so viewers that
/// do not inherit from the master draw every line at the top-left corner. Put
/// explicit positions, type sizes and colours on every slide instead.
fn rewrite_pptx_slides(bytes: Vec<u8>, slides: &[(String, Vec<String>)]) -> Result<Vec<u8>> {
    use std::io::{Cursor, Read, Write};
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        entries.push((file.name().to_string(), data));
    }
    for (index, (title, items)) in slides.iter().enumerate() {
        let name = format!("ppt/slides/slide{}.xml", index + 1);
        let xml = pptx_slide_xml(title, items, index + 1, slides.len());
        if let Some(entry) = entries.iter_mut().find(|(entry, _)| entry == &name) {
            entry.1 = xml.into_bytes();
        } else {
            entries.push((name, xml.into_bytes()));
        }
    }
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &entries {
            writer.start_file(name, options)?;
            writer.write_all(data)?;
        }
        writer.finish()?;
    }
    Ok(buffer.into_inner())
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// Escapes a run for a PDF literal string.
///
/// The base fonts use WinAnsi, so a character is written as one byte; passing
/// UTF-8 through would render `—` as `â€”`.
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
            '\u{2022}' => out.push_str("\\225"),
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

const PAGE_WIDTH: f64 = 612.0;
const PAGE_HEIGHT: f64 = 792.0;
const MARGIN_LEFT: f64 = 56.0;
const MARGIN_RIGHT: f64 = 56.0;
const MARGIN_TOP: f64 = 60.0;
const MARGIN_BOTTOM: f64 = 58.0;
const CONTENT_WIDTH: f64 = PAGE_WIDTH - MARGIN_LEFT - MARGIN_RIGHT;

struct PdfPage {
    ops: Vec<String>,
}

struct PdfLayout {
    pages: Vec<PdfPage>,
    ops: Vec<String>,
    y: f64,
}

impl PdfLayout {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            ops: Vec::new(),
            y: PAGE_HEIGHT - MARGIN_TOP,
        }
    }

    fn new_page(&mut self) {
        if !self.ops.is_empty() {
            self.pages.push(PdfPage {
                ops: std::mem::take(&mut self.ops),
            });
        }
        self.y = PAGE_HEIGHT - MARGIN_TOP;
    }

    fn finish(mut self) -> Vec<Vec<String>> {
        if !self.ops.is_empty() || self.pages.is_empty() {
            self.pages.push(PdfPage {
                ops: std::mem::take(&mut self.ops),
            });
        }
        self.pages.into_iter().map(|page| page.ops).collect()
    }

    fn ensure(&mut self, height: f64) {
        if self.y - height < MARGIN_BOTTOM {
            self.new_page();
        }
    }

    fn text(&mut self, font: &str, size: f64, x: f64, y: f64, text: &str) {
        self.ops.push(format!(
            "BT /{font} {size} Tf 1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj ET",
            pdf_escape(text)
        ));
    }

    fn set_color(&mut self, r: f64, g: f64, b: f64, stroke: bool) {
        self.ops
            .push(format!("{r:.3} {g:.3} {b:.3} {} ", if stroke { "RG" } else { "rg" }));
    }
}

/// Rough Helvetica width in em units, enough to wrap lines predictably.
fn font_factor(mono: bool) -> f64 {
    if mono {
        0.6
    } else {
        0.52
    }
}

fn wrap_to_width(text: &str, width: f64, size: f64, mono: bool) -> Vec<String> {
    let max_chars = ((width / (size * font_factor(mono))).floor() as usize).max(8);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_chars = word.chars().count();
        let current_chars = current.chars().count();
        if !current.is_empty() && current_chars + 1 + word_chars > max_chars {
            lines.push(std::mem::take(&mut current));
        }
        if word_chars > max_chars {
            // Break a very long token by character so it never leaves the page.
            let mut chunk = String::new();
            for ch in word.chars() {
                chunk.push(ch);
                if chunk.chars().count() >= max_chars {
                    if !current.is_empty() {
                        lines.push(std::mem::take(&mut current));
                    }
                    lines.push(std::mem::take(&mut chunk));
                }
            }
            if !chunk.is_empty() {
                current = chunk;
            }
            continue;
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

fn render_heading(layout: &mut PdfLayout, level: usize, text: &str) {
    let (size, before, after, color) = match level {
        1 => (19.0, 14.0, 8.0, (0.06, 0.09, 0.16)),
        2 => (14.0, 12.0, 6.0, (0.11, 0.31, 0.85)),
        3 => (11.5, 9.0, 4.0, (0.20, 0.25, 0.33)),
        _ => (10.5, 8.0, 3.0, (0.28, 0.33, 0.41)),
    };
    let lines = wrap_to_width(text, CONTENT_WIDTH, size, false);
    let height = before + lines.len() as f64 * (size * 1.35) + after;
    layout.ensure(height);
    layout.y -= before;
    layout.set_color(color.0, color.1, color.2, false);
    for line in lines {
        layout.ensure(size * 1.35);
        layout.text("F2", size, MARGIN_LEFT, layout.y - size, &line);
        layout.y -= size * 1.35;
    }
    if level == 1 {
        layout.set_color(0.15, 0.39, 0.92, true);
        layout.ops.push(format!(
            "0.8 w {MARGIN_LEFT:.2} {:.2} m {:.2} {:.2} l S",
            layout.y - 2.0,
            MARGIN_LEFT + CONTENT_WIDTH,
            layout.y - 2.0
        ));
        layout.y -= 8.0;
    } else {
        layout.y -= after;
    }
}

fn render_paragraph(layout: &mut PdfLayout, text: &str, size: f64, indent: f64, color: (f64, f64, f64)) {
    let lines = wrap_to_width(text, CONTENT_WIDTH - indent, size, false);
    let leading = size * 1.45;
    layout.ensure(leading);
    layout.set_color(color.0, color.1, color.2, false);
    for line in lines {
        layout.ensure(leading);
        layout.text("F1", size, MARGIN_LEFT + indent, layout.y - size, &line);
        layout.y -= leading;
    }
    layout.y -= 5.0;
}

fn render_list_item(
    layout: &mut PdfLayout,
    marker: &str,
    text: &str,
    depth: usize,
) {
    let size = 10.5;
    let leading = size * 1.45;
    let indent = 14.0 + depth as f64 * 16.0;
    let marker_width = if marker == "•" { 12.0 } else { 18.0 };
    let lines = wrap_to_width(text, CONTENT_WIDTH - indent - marker_width, size, false);
    layout.ensure(leading);
    layout.set_color(0.12, 0.16, 0.24, false);
    layout.ensure(leading);
    layout.text("F1", size, MARGIN_LEFT + indent, layout.y - size, marker);
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            layout.ensure(leading);
        }
        layout.text("F1", size, MARGIN_LEFT + indent + marker_width, layout.y - size, line);
        layout.y -= leading;
    }
    layout.y -= 2.0;
}

fn render_quote(layout: &mut PdfLayout, text: &str) {
    let size = 10.0;
    let leading = size * 1.45;
    let indent = 18.0;
    let lines = wrap_to_width(text, CONTENT_WIDTH - indent - 8.0, size, false);
    let block_height = lines.len() as f64 * leading + 10.0;
    layout.ensure(block_height);
    let top = layout.y + 2.0;
    layout.set_color(0.58, 0.64, 0.72, true);
    layout.ops.push(format!(
        "2.2 w {:.2} {:.2} m {:.2} {:.2} l S",
        MARGIN_LEFT + 4.0,
        top,
        MARGIN_LEFT + 4.0,
        top - block_height + 6.0
    ));
    layout.set_color(0.28, 0.33, 0.41, false);
    layout.y -= 4.0;
    for line in lines {
        layout.ensure(leading);
        layout.text("F1", size, MARGIN_LEFT + indent, layout.y - size, &line);
        layout.y -= leading;
    }
    layout.y -= 8.0;
}

fn render_code(layout: &mut PdfLayout, lines: &[String]) {
    let size = 8.8;
    let leading = size * 1.35;
    let pad = 8.0;
    let mut wrapped: Vec<String> = Vec::new();
    for line in lines {
        if line.is_empty() {
            wrapped.push(String::new());
        } else {
            wrapped.extend(wrap_to_width(line, CONTENT_WIDTH - pad * 2.0, size, true));
        }
    }
    // Split tall code blocks across pages.
    let mut index = 0;
    while index < wrapped.len() {
        let remaining = wrapped.len() - index;
        let available = ((layout.y - MARGIN_BOTTOM - pad * 2.0) / leading).floor().max(1.0) as usize;
        let take = remaining.min(available);
        let chunk = &wrapped[index..index + take];
        let chunk_height = chunk.len() as f64 * leading + pad * 2.0;
        layout.ensure(chunk_height);
        layout.set_color(0.95, 0.96, 0.97, false);
        layout.ops.push(format!(
            "{MARGIN_LEFT:.2} {:.2} {CONTENT_WIDTH:.2} {chunk_height:.2} re f",
            layout.y - chunk_height + 4.0
        ));
        layout.set_color(0.12, 0.16, 0.24, false);
        layout.y -= pad;
        for line in chunk {
            layout.text("F3", size, MARGIN_LEFT + pad, layout.y - size + 2.0, line);
            layout.y -= leading;
        }
        layout.y -= pad + 6.0;
        index += take;
        if index < wrapped.len() {
            layout.new_page();
        }
    }
}

fn render_table(layout: &mut PdfLayout, header: &[String], rows: &[Vec<String>]) {
    let columns = header.len().max(1);
    let size = 8.6;
    let leading = size * 1.35;
    let pad = 4.5;
    // Equal columns, with the first column slightly wider when there are few.
    let weights: Vec<f64> = (0..columns)
        .map(|index| if columns <= 3 && index == 0 { 1.15 } else { 1.0 })
        .collect();
    let total: f64 = weights.iter().sum();
    let widths: Vec<f64> = weights
        .iter()
        .map(|weight| CONTENT_WIDTH * weight / total)
        .collect();

    let draw_row = |layout: &mut PdfLayout, cells: &[String], is_header: bool, allow_break: bool| -> bool {
        let wrapped: Vec<Vec<String>> = (0..columns)
            .map(|index| {
                let value = cells.get(index).map(|cell| cell.as_str()).unwrap_or("");
                let text = if is_header { plain(value) } else { plain(value) };
                wrap_to_width(&text, widths[index] - pad * 2.0, size, false)
            })
            .collect();
        let line_count = wrapped.iter().map(|lines| lines.len()).max().unwrap_or(1);
        let row_height = line_count as f64 * leading + pad * 2.0;
        if allow_break && layout.y - row_height < MARGIN_BOTTOM {
            layout.new_page();
        }
        if layout.y - row_height < MARGIN_BOTTOM {
            return false;
        }
        // Cell background and borders.
        let top = layout.y;
        let bottom = top - row_height;
        if is_header {
            layout.set_color(0.91, 0.94, 0.98, false);
            for (index, width) in widths.iter().enumerate() {
                let x = MARGIN_LEFT + widths[..index].iter().sum::<f64>();
                layout
                    .ops
                    .push(format!("{x:.2} {bottom:.2} {width:.2} {row_height:.2} re f"));
            }
        }
        layout.set_color(0.78, 0.82, 0.88, true);
        layout.ops.push("0.5 w".to_string());
        layout.ops.push(format!(
            "{MARGIN_LEFT:.2} {top:.2} m {:.2} {top:.2} l {:.2} {bottom:.2} l {MARGIN_LEFT:.2} {bottom:.2} l h S",
            MARGIN_LEFT + CONTENT_WIDTH,
            MARGIN_LEFT + CONTENT_WIDTH
        ));
        let mut x = MARGIN_LEFT;
        for index in 0..columns {
            x += widths[index];
            layout.ops.push(format!("{x:.2} {top:.2} m {x:.2} {bottom:.2} l S"));
        }
        // Cell text.
        layout.set_color(0.12, 0.16, 0.24, false);
        let mut x = MARGIN_LEFT;
        for index in 0..columns {
            let font = if is_header { "F2" } else { "F1" };
            for (line_index, line) in wrapped[index].iter().enumerate() {
                layout.text(
                    font,
                    size,
                    x + pad,
                    top - pad - size - line_index as f64 * leading,
                    line,
                );
            }
            x += widths[index];
        }
        layout.y = bottom;
        true
    };

    // Header height estimate for page breaks.
    layout.ensure(60.0);
    if !draw_row(layout, &header.iter().map(|cell| plain(cell)).collect::<Vec<_>>(), true, true) {
        return;
    }
    for row in rows {
        let cells: Vec<String> = (0..columns)
            .map(|index| row.get(index).cloned().unwrap_or_default())
            .collect();
        let wrapped: Vec<Vec<String>> = (0..columns)
            .map(|index| wrap_to_width(&plain(&cells[index]), widths[index] - pad * 2.0, size, false))
            .collect();
        let line_count = wrapped.iter().map(|lines| lines.len()).max().unwrap_or(1);
        let row_height = line_count as f64 * leading + pad * 2.0;
        if layout.y - row_height < MARGIN_BOTTOM {
            layout.new_page();
            draw_row(layout, &header.iter().map(|cell| plain(cell)).collect::<Vec<_>>(), true, false);
        }
        draw_row(layout, &cells, false, false);
    }
    layout.y -= 12.0;
}

fn generate_pdf(content: &str) -> Result<Vec<u8>> {
    let blocks = parse_blocks(content);
    let mut layout = PdfLayout::new();
    for block in blocks {
        match block {
            Block::Heading(level, text) => render_heading(&mut layout, level, &plain(&text)),
            Block::Paragraph(text) => {
                render_paragraph(&mut layout, &plain(&text), 10.5, 0.0, (0.12, 0.16, 0.24))
            }
            Block::Bullet { depth, text } => render_list_item(&mut layout, "•", &plain(&text), depth),
            Block::Numbered { depth, marker, text } => {
                render_list_item(&mut layout, &format!("{marker} "), &plain(&text), depth)
            }
            Block::Quote(text) => render_quote(&mut layout, &plain(&text)),
            Block::Code(lines) => render_code(&mut layout, &lines),
            Block::Table { header, rows } => render_table(&mut layout, &header, &rows),
            Block::Rule => {
                layout.ensure(14.0);
                layout.set_color(0.78, 0.82, 0.88, true);
                layout.ops.push(format!(
                    "0.6 w {MARGIN_LEFT:.2} {:.2} m {:.2} {:.2} l S",
                    layout.y - 4.0,
                    MARGIN_LEFT + CONTENT_WIDTH,
                    layout.y - 4.0
                ));
                layout.y -= 14.0;
            }
        }
    }
    let pages = layout.finish();
    let page_count = pages.len();
    let first_font = 3 + page_count * 2;
    let f1 = first_font;
    let f2 = first_font + 1;
    let f3 = first_font + 2;

    let mut objects: Vec<String> = Vec::new();
    let kids: Vec<String> = (0..page_count)
        .map(|index| format!("{} 0 R", 3 + index * 2))
        .collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
        kids.join(" ")
    ));
    for (index, page) in pages.iter().enumerate() {
        let content_id = 4 + index * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_WIDTH} {PAGE_HEIGHT}] /Contents {content_id} 0 R /Resources << /Font << /F1 {f1} 0 R /F2 {f2} 0 R /F3 {f3} 0 R >> >> >>"
        ));
        let mut stream = String::from("q\n");
        for op in page {
            stream.push_str(op);
            stream.push('\n');
        }
        stream.push_str("Q\n");
        stream.push_str(&format!(
            "BT /F1 8 Tf 0.45 0.5 0.58 rg 1 0 0 1 56 {:.2} Tm (Axo  |  {} / {}) Tj ET\n",
            MARGIN_BOTTOM - 24.0,
            index + 1,
            page_count
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}endstream",
            stream.len(),
            stream
        ));
    }
    objects.push(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
    ));
    objects.push(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
    ));
    objects.push(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"
    ));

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
    fn docx_has_real_styles_lists_and_tables() {
        let content = "# Proposal\n\n## Ringkasan\n\nParagraf dengan **penekanan** dan `kode`.\n\n- Satu\n- Dua\n\n| Fase | Durasi |\n|---|---|\n| Discovery | 3 minggu |\n| Build | 10 minggu |";
        let bytes = generate("proposal.docx", content).expect("docx");
        let document = entry(&bytes, "word/document.xml").expect("document");
        let styles = entry(&bytes, "word/styles.xml").expect("styles");
        let rels = entry(&bytes, "word/_rels/document.xml.rels").expect("rels");
        let types = entry(&bytes, "[Content_Types].xml").expect("content types");
        assert!(styles.contains("w:styleId=\"Heading2\""), "{styles}");
        assert!(styles.contains("w:styleId=\"Title\""), "{styles}");
        assert!(rels.contains("styles.xml"), "{rels}");
        assert!(types.contains("/word/styles.xml"), "{types}");
        assert!(document.contains("<w:tbl>"), "{document}");
        assert!(document.contains("Discovery"), "{document}");
        assert!(document.contains("<w:b/>"), "{document}");
        assert!(document.contains("Heading2"), "{document}");
        assert!(document.contains("• "), "{document}");
        assert!(!document.contains("**penekanan**"), "{document}");
        assert!(!document.contains("|---|---|"), "{document}");
    }

    #[test]
    fn pptx_strips_markdown_markers() {
        let content = "# **Strategi**\n\n- Poin **penting** dengan `kode`\n- Poin kedua\n\n## Roadmap\n\n1. Tahap satu\n2. Tahap dua";
        let bytes = generate("deck.pptx", content).expect("pptx");
        let slide = entry(&bytes, "ppt/slides/slide1.xml").expect("slide 1");
        assert!(slide.contains("Strategi"), "{slide}");
        assert!(slide.contains("Poin penting dengan kode"), "{slide}");
        assert!(!slide.contains("**"), "{slide}");
        assert!(!slide.contains('`'), "{slide}");
        assert!(slide.contains("a:xfrm"), "{slide}");
        assert!(slide.contains("sz=\"4600\"") || slide.contains("sz=\"3600\""), "{slide}");
        assert!(slide.contains("sz=\"3000\""), "{slide}");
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
        let content = "```\naxo-file path=a.pdf\n```\n# Title\n\nBody dengan **tebal** dan [tautan](https://example.com).";
        let bytes = generate("a.pdf", content).expect("pdf");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!text.contains("axo-file"), "{text}");
        assert!(text.contains("Title"), "{text}");
        assert!(text.contains("Body dengan tebal dan tautan."), "{text}");
        assert!(!text.contains("**"), "{text}");
    }

    #[test]
    fn pdf_renders_tables_lists_and_code_without_raw_markdown() {
        let content = "# Laporan\n\n## Angka\n\n| Fase | Durasi |\n|---|---|\n| **Discovery** | 3 minggu |\n\n- Satu poin\n- Dua poin\n\n> Catatan penting\n\n```rust\nfn main() {}\n```";
        let bytes = generate("report.pdf", content).expect("pdf");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("Discovery"), "{text}");
        assert!(text.contains("3 minggu"), "{text}");
        assert!(text.contains("Satu poin"), "{text}");
        assert!(text.contains("Catatan penting"), "{text}");
        assert!(text.contains("fn main\\(\\) {}"), "{text}");
        assert!(!text.contains("|---"), "{text}");
        assert!(!text.contains("**"), "{text}");
        assert!(!text.contains("##"), "{text}");
    }

    #[test]
    fn one_sheet_file_remains() {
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
