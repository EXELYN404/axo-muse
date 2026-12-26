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
