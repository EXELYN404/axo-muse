//! A headless browser driven over the DevTools protocol with a persistent profile.

pub mod cdp;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use cdp::Cdp;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Serialize)]
pub struct PageState {
    pub session: String,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Interaction {
    #[serde(default)]
    pub session: Option<String>,
    pub action: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub delta_y: Option<f64>,
    #[serde(default)]
    pub url: Option<String>,
}

pub fn normalize_url(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }
    if trimmed.contains("://") || trimmed.starts_with("about:") || trimmed.starts_with("file:") {
        return trimmed.to_string();
    }
    format!("https://{trimmed}")
}

pub fn chromium_binary() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("AXO_CHROMIUM") {
        let path = PathBuf::from(value);
        if path.exists() {
            return Some(path);
        }
    }
    for candidate in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "chrome",
    ] {
        if let Ok(output) = std::process::Command::new("which").arg(candidate).output() {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !path.is_empty() {
                    return Some(PathBuf::from(path));
                }
            }
        }
    }
    None
}

pub struct BrowserSession {
    pub id: String,
    cdp: Cdp,
    child: Mutex<Option<Child>>,
    width: Mutex<u32>,
    height: Mutex<u32>,
    history: Mutex<(Vec<String>, usize)>,
}

impl BrowserSession {
    pub async fn launch(profile: &Path, start_url: &str, width: u32, height: u32) -> Result<Self> {
        let binary = chromium_binary().context(
            "no Chromium binary found; install chromium or set AXO_CHROMIUM",
        )?;
        let user_agent = browser_user_agent(&binary);
        fs::create_dir_all(profile)?;
        stop_stale_profile(profile);
        let _ = fs::remove_file(profile.join("DevToolsActivePort"));
        let child = std::process::Command::new(&binary)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                "--hide-scrollbars",
                "--mute-audio",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-blink-features=AutomationControlled",
                "--disable-features=Translate,MediaRouter",
                "--remote-debugging-address=127.0.0.1",
                "--remote-debugging-port=0",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--window-size={width},{height}"))
            .arg(start_url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("starting Chromium")?;

        let port = wait_for_port(profile)?;
        let ws_url = page_target(port).await?;
        let cdp = Cdp::connect(&ws_url).await?;
        cdp.call("Page.enable", json!({})).await?;
        cdp.call("Runtime.enable", json!({})).await?;
        // Sites such as Stack Overflow and npm block the `HeadlessChrome` token,
        // so present the same user agent as the installed desktop Chrome.
        let _ = cdp.call("Network.enable", json!({})).await;
        let _ = cdp
            .call(
                "Network.setUserAgentOverride",
                json!({
                    "userAgent": user_agent,
                    "acceptLanguage": "en-US,en;q=0.9",
                    "platform": "Linux x86_64"
                }),
            )
            .await;
        let _ = cdp
            .call(
                "Network.setExtraHTTPHeaders",
                json!({ "headers": { "Accept-Language": "en-US,en;q=0.9" } }),
            )
            .await;
        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )
        .await?;

        let session = Self {
            id: uuid_like(),
            cdp,
            child: Mutex::new(Some(child)),
            width: Mutex::new(width),
            height: Mutex::new(height),
            history: Mutex::new((Vec::new(), 0)),
        };
        // Headless Chromium may attach the first page target before the start
        // URL is loaded, so navigate explicitly once the session is wired up.
        if start_url != "about:blank" {
            session.navigate(start_url).await?;
        }
        Ok(session)
    }

    /// Plain text of the rendered page, bounded so a chat turn stays small.
    pub async fn text(&self) -> Result<String> {
        let value = self
            .cdp
            .evaluate(
                "JSON.stringify({url: location.href, title: document.title, text: (document.body ? document.body.innerText : '').slice(0, 24000)})",
            )
            .await?;
        let parsed: serde_json::Value =
            serde_json::from_str(value.as_str().unwrap_or("{}")).unwrap_or_default();
        Ok(parsed["text"].as_str().unwrap_or_default().to_string())
    }

    pub async fn state(&self) -> Result<PageState> {
        let value = self
            .cdp
            .evaluate("JSON.stringify({url: location.href, title: document.title})")
            .await?;
        let parsed: serde_json::Value =
            serde_json::from_str(value.as_str().unwrap_or("{}")).unwrap_or_default();
        Ok(PageState {
            session: self.id.clone(),
            url: parsed["url"].as_str().unwrap_or_default().to_string(),
            title: parsed["title"].as_str().unwrap_or_default().to_string(),
        })
    }

    pub async fn navigate(&self, url: &str) -> Result<PageState> {
        // History tokens are checked before URL normalisation, otherwise
        // `__back__` becomes `https://__back__` and lands on an error page.
        match url.trim() {
            "__back__" => return self.back().await,
            "__forward__" => return self.forward().await,
            "__reload__" => return self.reload().await,
            _ => {}
        }
        let target = normalize_url(url);
        let previous = self.current_url().await;
        self.cdp
            .call("Page.navigate", json!({ "url": target.clone() }))
            .await?;
        self.wait_for_navigation(&previous).await;
        self.wait_past_challenge().await;
        {
            let mut history = self.history.lock().unwrap();
            let index = history.1.min(history.0.len().saturating_sub(1));
            history.0.truncate(index + 1);
            history.0.push(target);
            history.1 = history.0.len() - 1;
        }
        self.state().await
    }

    pub async fn back(&self) -> Result<PageState> {
        if !self.can_back() {
            return self.state().await;
        }
        let target = {
            let mut history = self.history.lock().unwrap();
            history.1 = history.1.saturating_sub(1);
            history.0[history.1].clone()
        };
        self.load(&target).await
    }

    pub async fn forward(&self) -> Result<PageState> {
        if !self.can_forward() {
            return self.state().await;
        }
        let target = {
            let mut history = self.history.lock().unwrap();
            history.1 = (history.1 + 1).min(history.0.len() - 1);
            history.0[history.1].clone()
        };
        self.load(&target).await
    }

    pub async fn reload(&self) -> Result<PageState> {
        self.cdp.call("Page.reload", json!({})).await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
        self.wait_for_load().await;
        self.wait_past_challenge().await;
        self.state().await
    }

    async fn load(&self, target: &str) -> Result<PageState> {
        let previous = self.current_url().await;
        self.cdp
            .call("Page.navigate", json!({ "url": target }))
            .await?;
        self.wait_for_navigation(&previous).await;
        self.wait_past_challenge().await;
        self.state().await
    }

    async fn current_url(&self) -> String {
        self.state()
            .await
            .map(|state| state.url)
            .unwrap_or_default()
    }

    /// Waits until the new document is the active one. `readyState` alone is
    /// not enough: right after `Page.navigate` it still describes the old page.
    async fn wait_for_navigation(&self, previous: &str) {
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut error_since: Option<Instant> = None;
        loop {
            let ready = self
                .cdp
                .evaluate("JSON.stringify({url: location.href, ready: document.readyState})")
                .await
                .ok()
                .and_then(|value| serde_json::from_str::<serde_json::Value>(value.as_str()?).ok());
            if let Some(value) = ready {
                let url = value["url"].as_str().unwrap_or_default().to_string();
                let state = value["ready"].as_str().unwrap_or_default();
                let error_page = url.starts_with("chrome-error://");
                if error_page {
                    if error_since.is_none() {
                        error_since = Some(Instant::now());
                    }
                } else {
                    error_since = None;
                }
                let settled = state == "complete" || state == "interactive";
                let moved = url != previous;
                let failed = error_since
                    .map(|since| since.elapsed() > Duration::from_millis(2500))
                    .unwrap_or(false);
                if (settled && moved && !error_page) || failed {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    return;
                }
            }
            if Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }

    pub fn can_back(&self) -> bool {
        let history = self.history.lock().unwrap();
        history.1 > 0
    }

    pub fn can_forward(&self) -> bool {
        let history = self.history.lock().unwrap();
        history.1 + 1 < history.0.len()
    }

    pub async fn resize(&self, width: u32, height: u32) -> Result<()> {
        {
            *self.width.lock().unwrap() = width.clamp(240, 1600);
            *self.height.lock().unwrap() = height.clamp(320, 2000);
        }
        self.cdp
            .call(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": self.width(),
                    "height": self.height(),
                    "deviceScaleFactor": 1,
                    "mobile": false
                }),
            )
            .await?;
        Ok(())
    }

    pub fn width(&self) -> u32 {
        *self.width.lock().unwrap()
    }

    pub fn height(&self) -> u32 {
        *self.height.lock().unwrap()
    }

    async fn wait_for_load(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(value) = self.cdp.evaluate("document.readyState").await {
                if value.as_str() == Some("complete") || value.as_str() == Some("interactive") {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }

    /// A bot challenge renders "Just a moment..." while its script runs. Give
    /// the script a short window to finish before the first frame is taken.
    async fn wait_past_challenge(&self) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let Ok(state) = self.state().await else { return };
            let challenged = state.title.contains("Just a moment")
                || state.url.contains("__cf_chl")
                || state.url.starts_with("https://challenges.cloudflare.com");
            if !challenged || Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    pub async fn click(&self, x: f64, y: f64) -> Result<()> {
        self.cdp
            .call(
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": x, "y": y }),
            )
            .await?;
        for kind in ["mousePressed", "mouseReleased"] {
            self.cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind, "x": x, "y": y, "button": "left",
                        "clickCount": 1, "buttons": if kind == "mousePressed" { 1 } else { 0 }
                    }),
                )
                .await?;
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
        Ok(())
    }

    pub async fn insert_text(&self, text: &str) -> Result<()> {
        self.cdp.call("Input.insertText", json!({ "text": text })).await?;
        Ok(())
    }

    pub async fn press_key(&self, key: &str) -> Result<()> {
        let (code, key_code) = match key {
            "Enter" | "Return" => ("Enter", 13),
            "Tab" => ("Tab", 9),
            "Backspace" => ("Backspace", 8),
            "Escape" => ("Escape", 27),
            "ArrowDown" => ("ArrowDown", 40),
            "ArrowUp" => ("ArrowUp", 38),
            other => (other, 0),
        };
        for kind in ["keyDown", "keyUp"] {
            let mut params = json!({
                "type": kind, "key": key, "code": code,
                "windowsVirtualKeyCode": key_code, "nativeVirtualKeyCode": key_code
            });
            if kind == "keyDown" {
                if let Some(character) = key.chars().next().filter(|_| key.chars().count() == 1) {
                    params["text"] = json!(character.to_string());
                }
            }
            self.cdp.call("Input.dispatchKeyEvent", params).await?;
        }
        Ok(())
    }

    pub async fn scroll(&self, delta_y: f64) -> Result<()> {
        self.cdp
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": (self.width() / 2) as f64,
                    "y": (self.height() / 2) as f64,
                    "deltaX": 0, "deltaY": delta_y
                }),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        Ok(())
    }

    pub async fn frame(&self) -> Result<String> {
        let result = self
            .cdp
            .call(
                "Page.captureScreenshot",
                json!({ "format": "png", "captureBeyondViewport": false }),
            )
            .await?;
        let data = result["data"].as_str().unwrap_or_default();
        if data.is_empty() {
            bail!("the page produced no screenshot");
        }
        Ok(format!("data:image/png;base64,{data}"))
    }

    pub async fn interact(&self, interaction: &Interaction) -> Result<PageState> {
        match interaction.action.as_str() {
            "click" => {
                let before = self.current_url().await;
                self.click(interaction.x, interaction.y).await?;
                let after = self.current_url().await;
                if after != before {
                    self.wait_for_navigation(&before).await;
                    self.wait_past_challenge().await;
                    let settled = self.current_url().await;
                    if !settled.is_empty() && settled != before {
                        let mut history = self.history.lock().unwrap();
                        let index = history.1.min(history.0.len().saturating_sub(1));
                        history.0.truncate(index + 1);
                        history.0.push(settled);
                        history.1 = history.0.len() - 1;
                    }
                }
            }
            "type" => self.insert_text(interaction.text.as_deref().unwrap_or_default()).await?,
            "key" => self.press_key(interaction.key.as_deref().unwrap_or("Enter")).await?,
            "scroll" => self.scroll(interaction.delta_y.unwrap_or(400.0)).await?,
            "navigate" => return self.navigate(interaction.url.as_deref().unwrap_or_default()).await,
            other => bail!("unknown browser action `{other}`"),
        }
        self.state().await
    }

    pub fn close(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Reads the installed Chrome version so the user agent matches the binary.
fn browser_user_agent(binary: &Path) -> String {
    let major = std::process::Command::new(binary)
        .arg("--version")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
        .and_then(|text| {
            text.split_whitespace()
                .find(|part| part.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
                .and_then(|version| version.split('.').next().map(|value| value.to_string()))
        })
        .unwrap_or_else(|| "131".to_string());
    format!(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    )
}

/// Kills Chromium processes still holding this profile (for example after a
/// server restart) so the profile lock does not block a new debugging port.
fn stop_stale_profile(profile: &Path) {
    let needle = format!("--user-data-dir={}", profile.display());
    let Ok(entries) = fs::read_dir("/proc") else { return };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|value| value.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(command) = fs::read(entry.path().join("cmdline")) else { continue };
        let command = String::from_utf8_lossy(&command);
        if command.contains(&needle) && command.contains("chrom") {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
    }
    std::thread::sleep(Duration::from_millis(500));
}

fn wait_for_port(profile: &Path) -> Result<u16> {
    let port_file = profile.join("DevToolsActivePort");
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        if let Ok(contents) = fs::read_to_string(&port_file) {
            if let Some(port) = contents.lines().next().and_then(|line| line.trim().parse().ok()) {
                return Ok(port);
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    bail!("Chromium did not open a debugging port");
}

async fn page_target(port: u16) -> Result<String> {
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        let url = format!("http://127.0.0.1:{port}/json/list");
        if let Ok(response) = client.get(&url).send().await {
            if let Ok(targets) = response.json::<serde_json::Value>().await {
                if let Some(targets) = targets.as_array() {
                    for target in targets {
                        if target["type"].as_str() == Some("page") {
                            if let Some(ws) = target["webSocketDebuggerUrl"].as_str() {
                                return Ok(ws.to_string());
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    bail!("Chromium exposed no page target")
}

fn uuid_like() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{:x}", now)
}

pub struct BrowserManager {
    sessions: Mutex<HashMap<String, Arc<BrowserSession>>>,
    profile: PathBuf,
    width: u32,
    height: u32,
}

impl BrowserManager {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            profile: data_dir.join("browser-profile"),
            width: 390,
            height: 720,
        }
    }

    pub fn profile(&self) -> &Path {
        &self.profile
    }

    pub fn is_available(&self) -> bool {
        chromium_binary().is_some()
    }

    pub fn active(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    fn session(&self, id: Option<&str>) -> Result<Arc<BrowserSession>> {
        let sessions = self.sessions.lock().unwrap();
        match id {
            Some(id) => sessions
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("browser session `{id}` does not exist")),
            None => sessions
                .values()
                .next()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("no browser session is open")),
        }
    }

    pub async fn open(&self, url: &str) -> Result<PageState> {
        let target = normalize_url(url);
        // One persistent browser: opening another address navigates the live
        // session instead of spawning a second Chrome on the same profile.
        let existing = self.sessions.lock().unwrap().values().next().cloned();
        if let Some(session) = existing {
            let state = session.navigate(&target).await?;
            return Ok(PageState {
                session: session.id.clone(),
                ..state
            });
        }
        let session = Arc::new(
            BrowserSession::launch(&self.profile, &target, self.width, self.height).await?,
        );
        let state = session.state().await?;
        self.sessions
            .lock()
            .unwrap()
            .insert(session.id.clone(), Arc::clone(&session));
        Ok(PageState {
            session: session.id.clone(),
            ..state
        })
    }

    pub async fn interact(&self, interaction: &Interaction) -> Result<PageState> {
        let session = self.session(interaction.session.as_deref())?;
        session.interact(interaction).await
    }

    pub async fn navigate(&self, id: Option<&str>, url: &str) -> Result<PageState> {
        self.session(id)?.navigate(url).await
    }

    pub async fn frame(&self, id: Option<&str>) -> Result<String> {
        self.session(id)?.frame().await
    }

    pub async fn state(&self, id: Option<&str>) -> Result<PageState> {
        self.session(id)?.state().await
    }

    pub async fn text(&self, id: Option<&str>) -> Result<String> {
        self.session(id)?.text().await
    }

    pub fn browser(&self, id: Option<&str>) -> Result<Arc<BrowserSession>> {
        self.session(id)
    }

    pub fn close(&self) {
        let drained: Vec<Arc<BrowserSession>> = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.drain().map(|(_, session)| session).collect()
        };
        for session in drained {
            session.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_addresses() {
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("  https://axo.dev/x  "), "https://axo.dev/x");
        assert_eq!(normalize_url(""), "about:blank");
        assert_eq!(normalize_url("file:///tmp/page.html"), "file:///tmp/page.html");
    }

    #[tokio::test]
    async fn the_manager_starts_empty() {
        let manager = BrowserManager::new(Path::new("/tmp/axo-browser-test"));
        assert_eq!(manager.active(), 0);
        assert!(manager.frame(None).await.is_err());
    }

    #[test]
    fn interactions_deserialise_from_json() {
        let interaction: Interaction =
            serde_json::from_str(r#"{"action":"click","x":12,"y":34}"#).unwrap();
        assert_eq!(interaction.action, "click");
        assert_eq!(interaction.x, 12.0);
        assert!(interaction.text.is_none());
    }
}
