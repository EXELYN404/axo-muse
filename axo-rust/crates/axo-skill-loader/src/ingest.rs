//! Pulling public skill and MCP catalogs into the local index.

use reqwest::Client;
use serde::Serialize;

use crate::Registry;

#[derive(Debug, Clone, Serialize)]
pub struct SourceReport {
    pub source: String,
    pub added: usize,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestReport {
    pub scanned: usize,
    pub added: usize,
    pub entries: i64,
    pub sources: Vec<SourceReport>,
}

pub const CURATED_SKILL_REPOS: &[(&str, &str)] = &[
    ("anthropics/skills", "main"),
    ("obra/superpowers", "main"),
    ("addyosmani/agent-skills", "main"),
    ("sickn33/agentic-awesome-skills", "main"),
    ("VoltAgent/claude-code-skills", "main"),
    ("Samarth0211/awesome-claude-skills-2026", "master"),
    ("alirezarezvani/claude-skills", "main"),
    ("ComposioHQ/awesome-claude-skills", "master"),
];

pub const SKILL_TOPICS: &[&str] = &["claude-skills", "agent-skills", "mcp-server", "skill-sh"];

fn github_client() -> Client {
    Client::builder()
        .user_agent("Axo/0.1 (+https://github.com/EXELYN404/axo-muse)")
        .timeout(std::time::Duration::from_secs(45))
        .build()
        .unwrap_or_default()
}

fn github_token() -> Option<String> {
    std::env::var("GITHUB_TOKEN")
        .ok()
        .or_else(|| std::env::var("GH_TOKEN").ok())
        .filter(|token| !token.trim().is_empty())
}

fn category_for(path: &str) -> String {
    match path.split('/').next() {
        Some("document-skills") => "document-skills".to_string(),
        Some("example-skills") => "example-skills".to_string(),
        Some("skills") => "skill".to_string(),
        _ => "skill".to_string(),
    }
}

/// Reads the YAML frontmatter of a `SKILL.md` file without a YAML dependency.
pub fn parse_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut name = None;
    let mut description = None;
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("name:") {
            name = Some(value.trim().trim_matches('"').to_string());
        } else if let Some(value) = trimmed.strip_prefix("description:") {
            description = Some(value.trim().trim_matches('"').to_string());
        }
    }
    (name, description)
}

async fn fetch_tree(client: &Client, repo: &str, branch: &str) -> Result<reqwest::Response, String> {
    let url = format!("https://api.github.com/repos/{repo}/git/trees/{branch}?recursive=1");
    let mut request = client.get(&url);
    if let Some(token) = github_token() {
        request = request.bearer_auth(token);
    }
    request.send().await.map_err(|error| format!("request failed: {error}"))
}

async fn default_branch(client: &Client, repo: &str) -> Option<String> {
    let mut request = client.get(format!("https://api.github.com/repos/{repo}"));
    if let Some(token) = github_token() {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.ok()?;
    let value: serde_json::Value = response.json().await.ok()?;
    value["default_branch"].as_str().map(str::to_string)
}

/// Indexes every `SKILL.md` in a repository tree, plus each top-level skill
/// folder, so the index covers the plugin as well as the individual skill.
pub async fn ingest_repo(registry: &Registry, repo: &str, branch: &str) -> SourceReport {
    let client = github_client();
    let mut response = fetch_tree(&client, repo, branch).await;
    if !matches!(&response, Ok(tree) if tree.status().is_success()) {
        // Organisation repos rename and re-branch; follow the default branch.
        if let Some(default) = default_branch(&client, repo).await {
            if default != branch {
                response = fetch_tree(&client, repo, &default).await;
            }
        }
    }
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return SourceReport {
                source: repo.to_string(),
                added: 0,
                detail: error,
            }
        }
    };
    if !response.status().is_success() {
        return SourceReport {
            source: repo.to_string(),
            added: 0,
            detail: format!("GitHub returned {}", response.status()),
        };
    }
    let tree: serde_json::Value = match response.json().await {
        Ok(value) => value,
        Err(error) => {
            return SourceReport {
                source: repo.to_string(),
                added: 0,
                detail: format!("unreadable tree: {error}"),
            }
        }
    };
    let empty = Vec::new();
    let paths = tree["tree"].as_array().unwrap_or(&empty);
    let mut added = 0usize;
    let mut scanned = 0usize;
    for entry in paths {
        let Some(path) = entry["path"].as_str() else { continue };
        if !path.to_lowercase().ends_with("skill.md") {
            continue;
        }
        scanned += 1;
        let directory = path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        if directory.is_empty() {
            continue;
        }
        let name = directory.rsplit('/').next().unwrap_or(directory).to_string();
        let category = category_for(path);
        let skill_url = format!("https://github.com/{repo}/tree/{branch}/{directory}");
        if registry.upsert(&name, repo, &category, "", &skill_url) {
            added += 1;
        }
        if let Some((plugin, _)) = directory.split_once('/') {
            if plugin != name {
                let plugin_url = format!("https://github.com/{repo}/tree/{branch}/{plugin}");
                if registry.upsert(plugin, repo, "plugin", "", &plugin_url) {
                    added += 1;
                }
            }
        }
    }
    SourceReport {
        source: repo.to_string(),
        added,
        detail: format!("{scanned} SKILL.md files"),
    }
}

/// Indexes repositories that carry skill files under a GitHub topic.
pub async fn ingest_topic(registry: &Registry, topic: &str, pages: u32) -> SourceReport {
    let client = github_client();
    let mut added = 0usize;
    let mut scanned = 0usize;
    for page in 1..=pages {
        let url = format!(
            "https://api.github.com/search/repositories?q=topic:{topic}&per_page=100&page={page}"
        );
        let mut request = client.get(&url);
        if let Some(token) = github_token() {
            request = request.bearer_auth(token);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                return SourceReport {
                    source: format!("topic:{topic}"),
                    added,
                    detail: format!("request failed: {error}"),
                }
            }
        };
        if !response.status().is_success() {
            return SourceReport {
                source: format!("topic:{topic}"),
                added,
                detail: format!("GitHub returned {}", response.status()),
            };
        }
        let value: serde_json::Value = response.json().await.unwrap_or_default();
        let empty = Vec::new();
        let items = value["items"].as_array().unwrap_or(&empty);
        if items.is_empty() {
            break;
        }
        for item in items {
            let Some(full_name) = item["full_name"].as_str() else { continue };
            scanned += 1;
            let name = full_name.to_string();
            let summary = item["description"].as_str().unwrap_or_default();
            let html_url = item["html_url"].as_str().unwrap_or_default();
            let category = if topic.starts_with("mcp") { "mcp" } else { "skill" };
            if registry.upsert(&name, &format!("topic:{topic}"), category, summary, html_url) {
                added += 1;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    }
    SourceReport {
        source: format!("topic:{topic}"),
        added,
        detail: format!("{scanned} repositories"),
    }
}

/// Reads the official MCP registry, following its cursor pagination.
pub async fn ingest_mcp_registry(registry: &Registry, pages: u32) -> SourceReport {
    let client = github_client();
    let mut added = 0usize;
    let mut scanned = 0usize;
    let mut cursor: Option<String> = None;
    for _ in 0..pages {
        let mut url = "https://registry.modelcontextprotocol.io/v0/servers?limit=100".to_string();
        if let Some(value) = &cursor {
            url.push_str(&format!("&cursor={value}"));
        }
        let response = match client
            .get(&url)
            .header("accept", "application/json")
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                return SourceReport {
                    source: "registry.modelcontextprotocol.io".to_string(),
                    added,
                    detail: format!("request failed: {error}"),
                }
            }
        };
        if !response.status().is_success() {
            return SourceReport {
                source: "registry.modelcontextprotocol.io".to_string(),
                added,
                detail: format!("registry returned {}", response.status()),
            };
        }
        let value: serde_json::Value = response.json().await.unwrap_or_default();
        let servers = value["servers"]
            .as_array()
            .or_else(|| value["data"].as_array())
            .or_else(|| value.as_array())
            .cloned()
            .unwrap_or_default();
        if servers.is_empty() {
            break;
        }
        for server in servers {
            let entry = if server.get("server").is_some() {
                &server["server"]
            } else {
                &server
            };
            let name = entry["name"].as_str().unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            scanned += 1;
            let summary = entry["description"].as_str().unwrap_or_default();
            let site = entry["repository"]["url"]
                .as_str()
                .or_else(|| entry["websiteUrl"].as_str())
                .unwrap_or("");
            if registry.upsert(name, "mcp-registry", "mcp", summary, site) {
                added += 1;
            }
        }
        cursor = value["metadata"]["nextCursor"]
            .as_str()
            .map(|value| value.to_string());
        if cursor.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    SourceReport {
        source: "registry.modelcontextprotocol.io".to_string(),
        added,
        detail: format!("{scanned} servers"),
    }
}

/// Runs every source. One failing source never stops the others.
pub async fn ingest_all(registry: &Registry, topic_pages: u32, registry_pages: u32) -> IngestReport {
    let mut report = IngestReport {
        scanned: 0,
        added: 0,
        entries: 0,
        sources: Vec::new(),
    };
    for (repo, branch) in CURATED_SKILL_REPOS {
        let source = ingest_repo(registry, repo, branch).await;
        tracing::info!(source = %source.source, added = source.added, "{}", source.detail);
        report.scanned += source.added;
        report.added += source.added;
        report.sources.push(source);
    }
    for topic in SKILL_TOPICS {
        let source = ingest_topic(registry, topic, topic_pages).await;
        tracing::info!(source = %source.source, added = source.added, "{}", source.detail);
        report.scanned += source.added;
        report.added += source.added;
        report.sources.push(source);
    }
    let source = ingest_mcp_registry(registry, registry_pages).await;
    tracing::info!(source = %source.source, added = source.added, "{}", source.detail);
    report.scanned += source.added;
    report.added += source.added;
    report.sources.push(source);
    report.entries = registry.count();
    report
}

/// Fills the index with synthetic rows so the FTS5 latency budget can be proven
/// at 200k entries. These rows are never part of the shipped catalog.
pub fn seed_benchmark(registry: &Registry, count: usize) {
    let mut connection = registry.connection();
    let tx = connection.transaction().unwrap();
    for index in 0..count {
        tx.execute(
            "INSERT OR IGNORE INTO skills (name, source, category, summary, body)
             VALUES (?1, ?2, 'benchmark', ?3, ?4)",
            rusqlite::params![
                format!("benchmark-skill-{index}"),
                "benchmark",
                format!(
                    "Synthetic benchmark entry {index} for PDF, spreadsheet and slide work \
                     topic{}",
                    index % 4_000
                ),
                format!(
                    "benchmark body {index} topic{}: convert documents, extract tables, build \
                     decks, analyse spreadsheets with formulas and pivot tables",
                    index % 4_000
                ),
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_frontmatter_from_a_skill_file() {
        let text = "---\nname: pdf\ndescription: Process PDF files\n---\n\n# PDF\n";
        assert_eq!(
            parse_frontmatter(text),
            (
                Some("pdf".to_string()),
                Some("Process PDF files".to_string())
            )
        );
        assert_eq!(parse_frontmatter("# no frontmatter"), (None, None));
    }

    #[test]
    fn categorises_anthropic_plugins() {
        assert_eq!(category_for("document-skills/pdf/SKILL.md"), "document-skills");
        assert_eq!(category_for("example-skills/x/SKILL.md"), "example-skills");
        assert_eq!(category_for("other/SKILL.md"), "skill");
    }
}
