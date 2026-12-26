//! Lazy body fetch: a skill's `SKILL.md` is downloaded only when the index says
//! it is still missing, then cached under `.cache/fetched/`.

use std::fs;
use std::path::Path;

use crate::ingest::parse_frontmatter;
use crate::Registry;

/// Turns a GitHub tree link into the raw `SKILL.md` link for that folder.
pub fn raw_url_for(tree_url: &str) -> Option<String> {
    let rest = tree_url
        .strip_prefix("https://github.com/")
        .or_else(|| tree_url.strip_prefix("http://github.com/"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 5 || parts[2] != "tree" {
        return None;
    }
    let (owner, repo, branch) = (parts[0], parts[1], parts[3]);
    let path = parts[4..].join("/");
    Some(format!(
        "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{path}/SKILL.md"
    ))
}

fn cache_name(url: &str) -> String {
    let mut name: String = url
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() { character } else { '-' })
        .collect();
    if name.len() > 120 {
        name = name[name.len() - 120..].to_string();
    }
    format!("{name}.md")
}

/// Downloads at most `limit` pending bodies. Returns how many were stored.
pub async fn fetch_bodies(registry: &Registry, cache: &Path, limit: usize) -> usize {
    fs::create_dir_all(cache).ok();
    let client = match reqwest::Client::builder()
        .user_agent("Axo/0.1 (+https://github.com/EXELYN404/axo-muse)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(client) => client,
        Err(_) => return 0,
    };
    let mut stored = 0usize;
    for (name, source, url) in registry.pending_bodies(limit as i64) {
        let Some(raw) = raw_url_for(&url) else { continue };
        let Ok(response) = client.get(&raw).send().await else { continue };
        if !response.status().is_success() {
            continue;
        }
        let Ok(text) = response.text().await else { continue };
        let truncated: String = text.chars().take(8_000).collect();
        let _ = fs::write(cache.join(cache_name(&raw)), &truncated);
        let (_, summary) = parse_frontmatter(&text);
        registry.set_body(&name, &source, &truncated);
        if let Some(summary) = summary {
            registry.upsert(&name, &source, "skill", &summary, &url);
        }
        stored += 1;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }
    stored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_raw_links_from_tree_links() {
        assert_eq!(
            raw_url_for("https://github.com/anthropics/skills/tree/main/document-skills/pdf"),
            Some("https://raw.githubusercontent.com/anthropics/skills/main/document-skills/pdf/SKILL.md".to_string())
        );
        assert_eq!(raw_url_for("https://github.com/anthropics/skills"), None);
        assert_eq!(raw_url_for("https://example.test/x"), None);
    }

    #[test]
    fn cache_names_are_filesystem_safe() {
        let name = cache_name("https://raw.githubusercontent.com/a/b/main/x y/SKILL.md");
        assert!(!name.contains('/'));
        assert!(!name.contains(' '));
        assert!(name.ends_with(".md"));
    }
}
