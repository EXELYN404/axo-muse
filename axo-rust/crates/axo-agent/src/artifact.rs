//! Extracting workspace writes from an assistant reply.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FileBlock {
    pub path: String,
    pub content: String,
    pub language: String,
}

const FENCE: &str = "```";

/// Reads fences whose info string starts with `axo-file path=<relative>`.
pub fn extract(text: &str) -> Vec<FileBlock> {
    let mut blocks = Vec::new();
    let mut path: Option<String> = None;
    let mut language = String::new();
    let mut buffer: Vec<&str> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if path.is_none() {
            if let Some(info) = trimmed.strip_prefix(FENCE) {
                if let Some(rest) = info.trim().strip_prefix("axo-file") {
                    if let Some(value) = rest.trim().split_whitespace().find_map(|part| {
                        part.strip_prefix("path=").map(|path| path.trim_matches('"').to_string())
                    }) {
                        path = Some(value);
                        language = language_for(&path.clone().unwrap_or_default());
                        buffer.clear();
                    }
                }
            }
            continue;
        }
        if trimmed.starts_with(FENCE) {
            blocks.push(FileBlock {
                path: path.take().unwrap_or_default(),
                content: buffer.join("\n"),
                language: language.clone(),
            });
            buffer.clear();
            continue;
        }
        buffer.push(line);
    }
    blocks
}

fn language_for(path: &str) -> String {
    match path.rsplit('.').next() {
        Some("html") | Some("htm") => "html",
        Some("ts") => "ts",
        Some("tsx") => "tsx",
        Some("js") => "js",
        Some("jsx") => "jsx",
        Some("rs") => "rust",
        Some("py") => "python",
        Some("md") | Some("markdown") => "markdown",
        Some("css") => "css",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("sql") => "sql",
        Some("sh") => "bash",
        Some("yml") | Some("yaml") => "yaml",
        _ => "text",
    }
    .to_string()
}

/// The reply the engine should treat as files to write.
///
/// A small model sometimes ignores the `axo-file` instruction and answers in
/// plain prose. When the person named a file in the request, the engine wraps
/// the reply in that file instead of dropping the request.
pub fn ensure_requested(text: &str, prompt: &str) -> Option<String> {
    if !extract(text).is_empty() {
        return None;
    }
    let name = requested_file(prompt)?;
    let body: String = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("axo-file path=") && !trimmed.starts_with("```")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    Some(format!("{text}\n\n```axo-file path={name}\n{body}\n```\n"))
}

/// The first `name.docx`-style filename in the request, when it is a format the
/// engine can write.
fn requested_file(prompt: &str) -> Option<String> {
    let mut word = String::new();
    for character in prompt.chars().chain(std::iter::once(' ')) {
        if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
            word.push(character);
            continue;
        }
        let lower = word.trim_end_matches('.').to_ascii_lowercase();
        let named = lower
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && matches!(ext, "docx" | "xlsx" | "pptx" | "pdf"));
        if named {
            return Some(word.trim_matches('.').to_string());
        }
        word.clear();
    }
    None
}

/// Replaces the `axo-file` info string so the reply renders as ordinary code
/// while keeping the file content visible.
pub fn sanitize(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with(FENCE) && trimmed.contains("axo-file") {
            let block = extract_block_path(trimmed);
            let language = language_for(&block);
            let indent = &line[..line.len() - trimmed.len()];
            output.push_str(&format!("{indent}{FENCE}{language}\n"));
            continue;
        }
        output.push_str(line);
        output.push('\n');
    }
    output.trim_end().to_string()
}

fn extract_block_path(info: &str) -> String {
    info.split_whitespace()
        .find_map(|part| part.strip_prefix("path="))
        .map(|path| path.trim_matches('"').to_string())
        .unwrap_or_default()
}

pub fn preview(content: &str) -> String {
    content.lines().take(14).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "Here is the page.\n\n```axo-file path=demo/index.html\n<!doctype html>\n<h1>Hello</h1>\n```\n\nOpen it from Projects.";

    #[test]
    fn extracts_one_file_block() {
        let blocks = extract(REPLY);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].path, "demo/index.html");
        assert_eq!(blocks[0].content, "<!doctype html>\n<h1>Hello</h1>");
        assert_eq!(blocks[0].language, "html");
    }

    #[test]
    fn ignores_plain_code_blocks() {
        assert!(extract("```rust\nfn main() {}\n```").is_empty());
    }

    #[test]
    fn sanitizes_the_info_string_for_display() {
        let shown = sanitize(REPLY);
        assert!(shown.contains("```html"));
        assert!(!shown.contains("axo-file"));
        assert!(shown.contains("<h1>Hello</h1>"));
    }

    #[test]
    fn preview_is_bounded() {
        let content = (0..40).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        assert_eq!(preview(&content).lines().count(), 14);
    }
}

#[cfg(test)]
mod requested_tests {
    use super::*;

    #[test]
    fn a_named_file_wraps_a_plain_reply() {
        let reply = "# Brief\n\nPurpose and audience.";
        let wrapped = ensure_requested(reply, "save it as axo-brief.docx please").unwrap();
        assert!(wrapped.contains("axo-file path=axo-brief.docx"));
        assert_eq!(extract(&wrapped).len(), 1);
        assert_eq!(extract(&wrapped)[0].path, "axo-brief.docx");
    }

    #[test]
    fn an_existing_block_is_left_alone() {
        let reply = "```axo-file path=a.md\nhi\n```";
        assert!(ensure_requested(reply, "write b.docx").is_none());
    }

    #[test]
    fn no_named_file_means_no_extra_write() {
        assert!(ensure_requested("plain answer", "tell me about docx files").is_none());
        assert!(ensure_requested("plain answer", "explain .pdf format").is_none());
    }

    #[test]
    fn an_echoed_instruction_is_not_copied_into_the_file() {
        let reply = "```\naxo-file path=b.pdf\n```\n# Real body";
        let wrapped = ensure_requested(reply, "save as b.pdf").unwrap();
        let blocks = extract(&wrapped);
        assert_eq!(blocks.len(), 1);
        assert!(!blocks[0].content.contains("axo-file path="), "{}", blocks[0].content);
        assert!(blocks[0].content.contains("# Real body"));
    }

    #[test]
    fn a_sentence_final_filename_still_counts() {
        assert_eq!(
            requested_file("Save it as axo-brief.docx.").as_deref(),
            Some("axo-brief.docx")
        );
    }

    #[test]
    fn every_supported_format_is_detected() {
        for name in ["a.docx", "b.xlsx", "c.pptx", "d.pdf"] {
            let prompt = format!("make {name} now");
            assert_eq!(requested_file(&prompt).as_deref(), Some(name));
        }
    }
}
