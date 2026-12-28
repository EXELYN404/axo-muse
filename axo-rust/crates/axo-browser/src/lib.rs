//! A headless browser driven over the DevTools protocol with a persistent profile.
//!
//! Two engines speak the protocol: Obscura (the Rust engine, stealth transport)
//! and Chromium as the fallback when Obscura's binary is not on the machine.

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

/// Which engine renders the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EngineKind {
    ObscuraStealth,
    Chromium,
}

impl EngineKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::ObscuraStealth => "obscura-stealth",
            Self::Chromium => "chromium",
        }
    }

    /// The badge the Browser tab shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::ObscuraStealth => "Obscura Stealth",
            Self::Chromium => "Chromium",
        }
    }

    pub fn binary(self) -> &'static str {
        match self {
            Self::ObscuraStealth => "obscura",
            Self::Chromium => "chromium",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PageState {
    pub session: String,
    pub url: String,
    pub title: String,
}

/// One anchor on the current page, for readers that need to follow links.
#[derive(Debug, Clone, Default)]
pub struct Link {
    pub href: String,
    pub text: String,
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

fn which(name: &str) -> Option<PathBuf> {
    let output = std::process::Command::new("which").arg(name).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Where an engine binary may live: the override variable, the folders the app
/// ships or downloads one into, then `PATH`.
pub fn engine_binary(kind: EngineKind, search: &[PathBuf]) -> Option<PathBuf> {
    let (variable, file) = match kind {
        EngineKind::ObscuraStealth => (
            "AXO_OBSCURA",
            if cfg!(windows) { "obscura.exe" } else { "obscura" },
        ),
        EngineKind::Chromium => ("AXO_CHROMIUM", ""),
    };
    if let Ok(value) = std::env::var(variable) {
        let path = PathBuf::from(&value);
        if path.is_file() {
            return Some(path);
        }
        if let Some(found) = which(&value) {
            return Some(found);
        }
    }
    if !file.is_empty() {
        for dir in search {
            let candidate = dir.join(file);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let names: &[&str] = match kind {
        EngineKind::ObscuraStealth => &["obscura"],
        EngineKind::Chromium => &[
            "chromium",
            "chromium-browser",
            "google-chrome",
            "google-chrome-stable",
            "chrome",
        ],
    };
    names.iter().find_map(|name| which(name))
}

/// Chromium alone, for callers that drive the CLI rather than the protocol.
pub fn chromium_binary() -> Option<PathBuf> {
    engine_binary(EngineKind::Chromium, &[])
}

/// `AXO_BROWSER_ENGINE=chromium` pins the fallback engine; the default order is
/// Obscura first, Chromium when Obscura cannot run (Android ships neither).
pub fn engine_preference() -> Option<EngineKind> {
    match std::env::var("AXO_BROWSER_ENGINE")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "obscura" | "obscura-stealth" => Some(EngineKind::ObscuraStealth),
        "chromium" | "chrome" => Some(EngineKind::Chromium),
        _ => None,
    }
}

pub struct BrowserSession {
    pub id: String,
    pub kind: EngineKind,
    cdp: Cdp,
    child: Mutex<Option<Child>>,
    width: Mutex<u32>,
    height: Mutex<u32>,
    history: Mutex<(Vec<String>, usize)>,
}

impl BrowserSession {
    pub async fn launch(profile: &Path, start_url: &str, width: u32, height: u32) -> Result<Self> {
        Self::launch_with(profile, start_url, width, height, engine_preference(), &[]).await
    }

    /// Tries the preferred engine, then the other one, and reports every
    /// failure if neither starts.
    pub async fn launch_with(
        profile: &Path,
        start_url: &str,
        width: u32,
        height: u32,
        preference: Option<EngineKind>,
        search: &[PathBuf],
    ) -> Result<Self> {
        let order: [EngineKind; 2] = match preference {
            Some(EngineKind::Chromium) => [EngineKind::Chromium, EngineKind::ObscuraStealth],
            _ => [EngineKind::ObscuraStealth, EngineKind::Chromium],
        };
        let mut failures: Vec<String> = Vec::new();
        for kind in order {
            match Self::start(kind, profile, start_url, width, height, search).await {
                Ok(session) => return Ok(session),
                Err(error) => {
                    tracing::warn!(engine = kind.id(), "{error:#}");
                    failures.push(format!("{}: {error:#}", kind.label()));
                }
            }
        }
        bail!(
            "no browser engine could start ({}); install Obscura in .build/obscura, set AXO_OBSCURA, or install Chromium",
            failures.join("; ")
        )
    }

    async fn start(
        kind: EngineKind,
        profile: &Path,
        start_url: &str,
        width: u32,
        height: u32,
        search: &[PathBuf],
    ) -> Result<Self> {
        let binary = engine_binary(kind, search)
            .with_context(|| format!("no {} binary found", kind.label()))?;
        fs::create_dir_all(profile)?;
        stop_stale_profile(profile);
        let _ = fs::remove_file(profile.join("DevToolsActivePort"));

        let (child, port, user_agent) = match kind {
            EngineKind::ObscuraStealth => (
                spawn_obscura(&binary, profile)?,
                wait_for_ready_file(profile)?,
                None,
            ),
            EngineKind::Chromium => {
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
                (child, port, Some(browser_user_agent(&binary)))
            }
        };

        let ws_url = if kind == EngineKind::ObscuraStealth {
            // Obscura lists a placeholder page target, but `Page.navigate` only
            // works on a target this client created and attached itself.
            browser_ws_url(port).await?
        } else {
            page_target(port).await?
        };
        let cdp = Cdp::connect(&ws_url).await?;
        let cdp = if kind == EngineKind::ObscuraStealth {
            let created = cdp
                .call("Target.createTarget", json!({ "url": "about:blank" }))
                .await?;
            let target = created["targetId"]
                .as_str()
                .filter(|value| !value.is_empty())
                .context("Obscura created no page target")?
                .to_string();
            let attached = cdp
                .call(
                    "Target.attachToTarget",
                    json!({ "targetId": target, "flatten": true }),
                )
                .await?;
            let session = attached["sessionId"]
                .as_str()
                .filter(|value| !value.is_empty())
                .context("Obscura refused to attach the page")?
                .to_string();
            cdp.attach(&session)
        } else {
            cdp
        };
        cdp.call("Page.enable", json!({})).await?;
        cdp.call("Runtime.enable", json!({})).await?;
        let _ = cdp.call("Network.enable", json!({})).await;
        // Obscura's stealth build sets a consistent fingerprint itself; only
        // Chromium needs the user agent replaced, because `HeadlessChrome` is
        // blocked by sites such as Stack Overflow and npm.
        if let Some(user_agent) = user_agent {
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
        }
        let _ = cdp
            .call(
                "Network.setExtraHTTPHeaders",
                json!({ "headers": { "Accept-Language": "en-US,en;q=0.9" } }),
            )
            .await;
        // Best effort: a renderer that ignores viewport emulation still renders,
        // and the frame is resized from the screenshot instead.
        let _ = cdp
            .call(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
            )
            .await;

        let session = Self {
            id: uuid_like(),
            kind,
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

    pub fn engine(&self) -> EngineKind {
        self.kind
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

    /// Anchors matching `selector`, in document order, bounded by `limit`.
    pub async fn links(&self, selector: &str, limit: usize) -> Result<Vec<Link>> {
        let script = format!(
            "JSON.stringify([...document.querySelectorAll({selector})].slice(0, {limit}).map((a) => ({{\
                href: a.href || '', text: (a.textContent || '').trim().slice(0, 160)}})))",
            selector = serde_json::to_string(selector).unwrap_or_else(|_| "\"a\"".to_string()),
            limit = limit,
        );
        let value = self.cdp.evaluate(&script).await?;
        let parsed: serde_json::Value =
            serde_json::from_str(value.as_str().unwrap_or("[]")).unwrap_or_default();
        Ok(parsed
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let href = item["href"].as_str().unwrap_or_default().to_string();
                        if href.is_empty() {
                            return None;
                        }
                        Some(Link {
                            href,
                            text: item["text"].as_str().unwrap_or_default().to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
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

/// Kills browser processes still holding this profile (for example after a
/// server restart) so the profile lock does not block a new debugging port.
fn stop_stale_profile(profile: &Path) {
    let needle = profile.display().to_string();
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
        let command = String::from_utf8_lossy(&command).replace('\0', " ");
        if command.contains(&needle) && (command.contains("chrom") || command.contains("obscura")) {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
    }
    std::thread::sleep(Duration::from_millis(500));
}

/// Starts `obscura serve` with stealth transport on a loopback port. Port 0
/// lets the kernel pick one, so two Axo windows never fight over 9222.
fn spawn_obscura(binary: &Path, profile: &Path) -> Result<Child> {
    let port = std::env::var("AXO_OBSCURA_PORT")
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(0);
    let ready = profile.join("cdp-ready.json");
    let _ = fs::remove_file(&ready);
    std::process::Command::new(binary)
        .args(["serve", "--port", &port.to_string(), "--stealth", "--quiet"])
        .arg("--storage-dir")
        .arg(profile)
        .arg("--ready-file")
        .arg(&ready)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", binary.display()))
}

/// Obscura publishes its bound address as JSON once V8 is warm.
fn wait_for_ready_file(profile: &Path) -> Result<u16> {
    let ready = profile.join("cdp-ready.json");
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if let Ok(contents) = fs::read_to_string(&ready) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&contents) {
                if let Some(port) = value["port"].as_u64() {
                    return Ok(port as u16);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    bail!("Obscura did not publish a debugging port")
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

/// The browser-wide endpoint, used for targets this client creates itself.
async fn browser_ws_url(port: u16) -> Result<String> {
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(response) = client.get(&url).send().await {
            if let Ok(version) = response.json::<serde_json::Value>().await {
                if let Some(ws) = version["webSocketDebuggerUrl"].as_str() {
                    return Ok(ws.to_string());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Ok(format!("ws://127.0.0.1:{port}/devtools/browser"))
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
    search: Vec<PathBuf>,
    width: u32,
    height: u32,
}

impl BrowserManager {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_search(data_dir, data_dir.join("browser-profile"), &[])
    }

    /// `profile` is the persistent browser profile; `extra` are app-owned
    /// folders that may hold a downloaded engine binary, such as the resources
    /// bundled beside the desktop shell.
    pub fn with_search(data_dir: &Path, profile: PathBuf, extra: &[PathBuf]) -> Self {
        let mut search = vec![data_dir.join("obscura"), PathBuf::from(".build/obscura")];
        search.extend(extra.iter().cloned());
        Self {
            sessions: Mutex::new(HashMap::new()),
            profile,
            search,
            width: 390,
            height: 720,
        }
    }

    pub fn profile(&self) -> &Path {
        &self.profile
    }

    /// Folders that may hold a downloaded engine binary, so an isolated session
    /// (research) finds the same engine the Browser tab uses.
    pub fn search_paths(&self) -> &[PathBuf] {
        &self.search
    }

    /// Engines with a binary on this machine, in preference order.
    pub fn engines(&self) -> Vec<EngineKind> {
        [EngineKind::ObscuraStealth, EngineKind::Chromium]
            .into_iter()
            .filter(|kind| engine_binary(*kind, &self.search).is_some())
            .collect()
    }

    /// The engine of the live session, if one is open.
    pub fn engine(&self) -> Option<EngineKind> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .next()
            .map(|session| session.kind)
    }

    pub fn is_available(&self) -> bool {
        !self.engines().is_empty()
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
            BrowserSession::launch_with(
                &self.profile,
                &target,
                self.width,
                self.height,
                engine_preference(),
                &self.search,
            )
            .await?,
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

    #[test]
    fn engine_labels_name_the_badge() {
        assert_eq!(EngineKind::ObscuraStealth.label(), "Obscura Stealth");
        assert_eq!(EngineKind::ObscuraStealth.id(), "obscura-stealth");
        assert_eq!(EngineKind::Chromium.label(), "Chromium");
    }

    #[test]
    fn finds_a_bundled_engine_binary() {
        let dir = std::env::temp_dir().join(format!("axo-engine-{}", uuid_like()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(if cfg!(windows) { "obscura.exe" } else { "obscura" });
        fs::write(&file, b"#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(
            engine_binary(EngineKind::ObscuraStealth, &[dir.clone()]),
            Some(file)
        );
        fs::remove_dir_all(&dir).ok();
    }
}
