//! Live research: the browser really opens pages before the model answers.
//!
//! Research mode used to rely on the model's memory, which produced confident
//! answers with invented sources. This module runs a real headless session, asks
//! DuckDuckGo for the query, opens the first usable results, and hands their text
//! to the model as the only permitted facts.
//!
//! On devices without a browser (Android ships none) it falls back to a plain
//! HTTP lookup against the Wikipedia search API, which is free, keyless and
//! returns current, citable articles.

use std::path::PathBuf;
use std::time::Duration;

use axo_browser::BrowserSession;

/// How long the whole lookup may take before the chat answers without it.
const BUDGET: Duration = Duration::from_secs(70);
const MAX_PAGES: usize = 2;
const MAX_CHARS_PER_PAGE: usize = 4_000;

pub struct Source {
    pub url: String,
    pub title: String,
    pub text: String,
}

/// Pages a research answer may cite. Empty when nothing could be opened, which
/// is the honest state the model must describe instead of guessing.
pub async fn gather(query: &str, search_paths: &[PathBuf]) -> Vec<Source> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    match tokio::time::timeout(BUDGET, gather_inner(query, search_paths)).await {
        Ok(sources) => sources,
        Err(_) => {
            tracing::warn!("research budget exhausted");
            Vec::new()
        }
    }
}

async fn gather_inner(query: &str, search_paths: &[PathBuf]) -> Vec<Source> {
    // Try the real browser first (desktop/CI with Chromium or Obscura).
    let browser_sources = browser_gather(query, search_paths).await;
    if !browser_sources.is_empty() {
        return browser_sources;
    }
    // No browser (or it found nothing): fall back to a keyless HTTP search so
    // research still returns current, citable facts on every platform.
    http_sources(query).await
}

async fn browser_gather(query: &str, search_paths: &[PathBuf]) -> Vec<Source> {
    let profile = research_profile();
    let typed = explicit_urls(query);
    let start = typed
        .first()
        .cloned()
        .unwrap_or_else(|| search_endpoint(query));
    let session = match BrowserSession::launch_with(
        &profile,
        &start,
        1280,
        900,
        axo_browser::engine_preference(),
        search_paths,
    )
    .await
    {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!(%error, "research browser failed to launch");
            return Vec::new();
        }
    };

    let targets = if typed.is_empty() {
        search(&session).await
    } else {
        typed
    };
    tracing::info!(targets = targets.len(), engine = session.engine().id(), "research targets");

    let mut sources = Vec::new();
    for url in targets.into_iter().take(MAX_PAGES) {
        if let Some(source) = read(&session, &url).await {
            sources.push(source);
        }
    }
    session.close();
    sources
}

/// Keyless HTTP search fallback. Uses the Wikipedia opensearch + extracts API,
/// which needs no API key and returns current, citable article text.
async fn http_sources(query: &str) -> Vec<Source> {
    let client = match reqwest::Client::builder()
        .user_agent("Axo/0.1 (+https://github.com/EXELYN404/axo-muse)")
        .timeout(Duration::from_secs(20))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, "research http client failed");
            return Vec::new();
        }
    };

    let mut sources = Vec::new();
    for lang in ["id", "en"] {
        if sources.len() >= MAX_PAGES {
            break;
        }
        let titles = opensearch(&client, query, lang).await;
        for title in titles {
            if sources.len() >= MAX_PAGES {
                break;
            }
            if let Some(source) = wikipedia_extract(&client, &title, lang).await {
                sources.push(source);
            }
        }
    }
    sources
}

async fn opensearch(client: &reqwest::Client, query: &str, lang: &str) -> Vec<String> {
    let url = format!(
        "https://{lang}.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&srlimit=3&format=json",
        urlencode(query)
    );
    let response = match client.get(&url).send().await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, "research search failed");
            return Vec::new();
        }
    };
    let body: serde_json::Value = match response.json().await {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(%error, "research search parse failed");
            return Vec::new();
        }
    };
    body.get("query")
        .and_then(|q| q.get("search"))
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("title").and_then(|t| t.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

async fn wikipedia_extract(client: &reqwest::Client, title: &str, lang: &str) -> Option<Source> {
    let url = format!(
        "https://{lang}.wikipedia.org/w/api.php?action=query&prop=extracts&explaintext=1&exintro=0&titles={}&format=json",
        urlencode(title)
    );
    let response = client.get(&url).send().await.ok()?;
    let body: serde_json::Value = response.json().await.ok()?;
    let pages = body.get("query")?.get("pages")?.as_object()?;
    let page = pages.values().next()?;
    let pageid = page.get("pageid")?.as_i64()?;
    if pageid < 0 {
        return None;
    }
    let text = page.get("extract")?.as_str()?.trim().to_string();
    if text.len() < 200 {
        return None;
    }
    let article_url = format!(
        "https://{lang}.wikipedia.org/wiki/{}",
        urlencode(title).replace('+', "_")
    );
    Some(Source {
        url: article_url,
        title: page
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or(title)
            .to_string(),
        text: text.chars().take(MAX_CHARS_PER_PAGE).collect(),
    })
}

/// A throwaway profile: research must not disturb the Browser tab's session.
fn research_profile() -> PathBuf {
    let base = std::env::var("AXO_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".cache"));
    base.join("research-profile")
}

/// A URL the person typed is the strongest signal, so it is used before search.
fn explicit_urls(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|word| word.starts_with("http://") || word.starts_with("https://"))
        .map(|word| word.trim_matches(|c: char| matches!(c, ',' | '.' | ')' | ']' | ';')).to_string())
        .collect()
}

fn search_endpoint(query: &str) -> String {
    format!(
        "https://lite.duckduckgo.com/lite/?q={}",
        urlencode(&query.chars().take(200).collect::<String>())
    )
}

/// Reads the result anchors of the search page the session was launched on.
async fn search(session: &BrowserSession) -> Vec<String> {
    let mut last = 0;
    for _ in 0..60 {
        let anchors = session.links("a[href]", 400).await.unwrap_or_default();
        last = anchors.len();
        let mut seen: Vec<String> = Vec::new();
        let targets: Vec<String> = anchors
            .into_iter()
            .filter_map(|link| decode_redirect(&link.href))
            .filter(|url| url.starts_with("http") && !skip(url))
            .filter(|url| {
                if seen.contains(url) {
                    return false;
                }
                seen.push(url.clone());
                true
            })
            .take(MAX_PAGES)
            .collect();
        if !targets.is_empty() {
            if let Ok(state) = session.state().await {
                tracing::info!(targets = targets.len(), url = %state.url, "research search page");
            }
            return targets;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    tracing::info!(raw = last, "research search found no usable result");
    Vec::new()
}

/// DuckDuckGo wraps results as `/l/?uddg=<encoded target>`.
fn decode_redirect(href: &str) -> Option<String> {
    if href.starts_with("http") && !href.contains("duckduckgo.com/l/") {
        return Some(href.to_string());
    }
    let query = href.split("uddg=").nth(1)?;
    let encoded = query.split('&').next()?;
    Some(percent_decode(encoded))
}

fn skip(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["duckduckgo.com", "youtube.com", "pinterest.", "facebook.com", "x.com/"]
        .iter()
        .any(|host| lower.contains(host))
}

async fn read(session: &BrowserSession, url: &str) -> Option<Source> {
    let state = match session.navigate(url).await {
        Ok(state) => state,
        Err(error) => {
            tracing::warn!(%error, %url, "research page failed");
            return None;
        }
    };
    let mut text = String::new();
    for _ in 0..40 {
        text = session.text().await.unwrap_or_default();
        if text.trim().len() > 400 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let trimmed = text.trim();
    tracing::info!(%url, chars = trimmed.len(), title = %state.title, "research page read");
    if trimmed.len() < 400 || is_challenge(&state.title, trimmed) {
        tracing::info!(%url, "research page had no usable text");
        return None;
    }
    Some(Source {
        url: state.url,
        title: state.title,
        text: trimmed.chars().take(MAX_CHARS_PER_PAGE).collect(),
    })
}

fn is_challenge(title: &str, text: &str) -> bool {
    let lower_title = title.to_ascii_lowercase();
    lower_title.contains("just a moment")
        || lower_title.contains("attention required")
        || text.to_ascii_lowercase().contains("performing security verification")
}

/// The context block the model must answer from.
pub fn context(sources: &[Source]) -> Option<String> {
    if sources.is_empty() {
        return None;
    }
    let mut out = String::from(
        "Live pages opened by the Axo browser for this request. These are the only facts you may \
         state as current. Cite each claim with the URL it came from. If a page does not contain \
         what the person asked for, say what is missing instead of filling the gap from memory.\n",
    );
    for (index, source) in sources.iter().enumerate() {
        out.push_str(&format!(
            "\n[{}] {}\n{}\n{}\n",
            index + 1,
            source.title,
            source.url,
            source.text
        ));
    }
    Some(out)
}

fn urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&input[index + 1..index + 3], 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_urls_are_trimmed_of_punctuation() {
        let urls = explicit_urls("compare https://example.com/a, and http://example.org/b.");
        assert_eq!(urls, vec!["https://example.com/a", "http://example.org/b"]);
    }

    #[test]
    fn redirects_are_decoded_to_the_target() {
        let href = "https://duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fpi%3Fv%3D1&rut=x";
        assert_eq!(decode_redirect(href).as_deref(), Some("https://example.com/pi?v=1"));
    }

    #[test]
    fn challenge_pages_are_not_facts() {
        assert!(is_challenge("Just a moment...", "checking your browser"));
        assert!(!is_challenge("Raspberry Pi 5", "A small single board computer"));
    }

    #[test]
    fn empty_sources_produce_no_context() {
        assert!(context(&[]).is_none());
        let sources = vec![Source {
            url: "https://example.com".to_string(),
            title: "Example".to_string(),
            text: "Real text".to_string(),
        }];
        let block = context(&sources).unwrap();
        assert!(block.contains("https://example.com"));
        assert!(block.contains("Real text"));
    }

    #[test]
    fn search_queries_are_encoded() {
        assert_eq!(urlencode("raspberry pi 5 & price"), "raspberry+pi+5+%26+price");
    }
}

