//! In-app updates.
//!
//! `check` reads the release list straight from GitHub, `apply` stages the web
//! bundle the release ships next to the native installers. Pro installs follow
//! the day-zero channel (pre-releases included) and may apply silently; Free
//! installs follow the stable channel and always confirm first. The staged
//! bundle is what a shell loads on the next reload, and the skill/model catalog
//! is refreshed by the server right after a successful apply.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const RELEASES: &str = "https://api.github.com/repos/EXELYN404/axo-muse/releases";
const MAX_BUNDLE: usize = 200 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Pro,
    Free,
}

impl Channel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pro => "pro",
            Self::Free => "free",
        }
    }

    pub fn parse(value: &str) -> Self {
        if value.eq_ignore_ascii_case("pro") {
            Self::Pro
        } else {
            Self::Free
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub url: String,
    pub prerelease: bool,
    pub published_at: Option<String>,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub current: String,
    pub channel: Channel,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release: Option<Release>,
    pub bundle: Option<Asset>,
    pub installed: Option<Installed>,
    /// Pro applies silently; Free shows a banner with a button.
    pub silent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub version: String,
    pub channel: Channel,
    pub applied_at: i64,
    pub path: String,
    pub files: usize,
    pub bytes: usize,
}

pub struct Updater {
    dir: PathBuf,
    client: reqwest::Client,
}

impl Updater {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn state(&self) -> Option<Installed> {
        let raw = std::fs::read_to_string(self.dir.join("state.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Where the shell finds the newest staged web bundle.
    pub fn staged_web_dir(&self) -> Option<PathBuf> {
        let installed = self.state()?;
        let path = PathBuf::from(installed.path);
        path.is_dir().then_some(path)
    }

    /// The staged bundle only counts when it can actually boot a webview.
    pub fn active_web_dir(&self) -> Option<PathBuf> {
        self.staged_web_dir()
            .filter(|path| path.join("index.html").is_file())
    }

    pub async fn check(&self, channel: Channel, current: &str) -> Result<Check> {
        let payload = self.releases().await?;
        let releases = parse_releases(&payload);
        let picked = pick_release(&releases, channel);
        let bundle = picked.as_ref().and_then(|release| pick_bundle(&release.assets));
        let latest = picked.as_ref().map(|release| release.version.clone());
        let update_available = picked
            .as_ref()
            .is_some_and(|release| is_newer(&release.version, current));

        Ok(Check {
            current: current.to_string(),
            channel,
            latest,
            update_available,
            release: picked,
            bundle,
            installed: self.state(),
            silent: channel == Channel::Pro,
        })
    }

    /// Downloads and stages the newest web bundle for the given channel.
    pub async fn apply(&self, channel: Channel, current: &str) -> Result<Installed> {
        let check = self.check(channel, current).await?;
        let release = check
            .release
            .ok_or_else(|| anyhow!("no release is published for this channel"))?;
        let bundle = check
            .bundle
            .ok_or_else(|| anyhow!("release {} has no web bundle", release.version))?;

        let response = self
            .client
            .get(&bundle.url)
            .header("accept", "application/octet-stream")
            .header("user-agent", "axo-updater")
            .send()
            .await
            .context("cannot download the update bundle")?;
        if !response.status().is_success() {
            return Err(anyhow!("download answered {}", response.status()));
        }
        let bytes = response.bytes().await.context("update bundle was cut short")?;
        if bytes.len() > MAX_BUNDLE {
            return Err(anyhow!("update bundle is larger than the {MAX_BUNDLE} byte cap"));
        }

        self.stage_bytes(&release.version, channel, &bytes)
    }

    /// Extracts a bundle that was already downloaded. `apply` calls this, and a
    /// local build or a test can stage a bundle without touching the network.
    pub fn stage_bytes(&self, version: &str, channel: Channel, bytes: &[u8]) -> Result<Installed> {
        let target = self.dir.join(version).join("web");
        let files = extract_zip(bytes, &target)?;
        if !target.join("index.html").is_file() {
            return Err(anyhow!("the bundle has no index.html"));
        }
        let installed = Installed {
            version: version.to_string(),
            channel,
            applied_at: now(),
            path: target.display().to_string(),
            files,
            bytes: bytes.len(),
        };
        std::fs::create_dir_all(&self.dir).ok();
        std::fs::write(
            self.dir.join("state.json"),
            serde_json::to_vec_pretty(&installed)?,
        )?;
        tracing::info!(
            version = %installed.version,
            files = installed.files,
            bytes = installed.bytes,
            "staged a web update"
        );
        Ok(installed)
    }

    async fn releases(&self) -> Result<Value> {
        let response = self
            .client
            .get(RELEASES)
            .query(&[("per_page", "15")])
            .header("accept", "application/vnd.github+json")
            .header("user-agent", "axo-updater")
            .send()
            .await
            .context("cannot reach the release feed")?;
        if !response.status().is_success() {
            return Err(anyhow!("release feed answered {}", response.status()));
        }
        response.json().await.context("release feed returned no JSON")
    }
}

pub fn parse_releases(payload: &Value) -> Vec<Release> {
    let Some(items) = payload.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let tag = item.get("tag_name")?.as_str()?.to_string();
            let version = tag.trim_start_matches('v').to_string();
            let assets = item
                .get("assets")
                .and_then(|value| value.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|asset| {
                            Some(Asset {
                                name: asset.get("name")?.as_str()?.to_string(),
                                url: asset.get("browser_download_url")?.as_str()?.to_string(),
                                size: asset.get("size").and_then(|size| size.as_u64()).unwrap_or(0),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Release {
                version,
                tag,
                notes: item
                    .get("body")
                    .and_then(|body| body.as_str())
                    .unwrap_or_default()
                    .to_string(),
                url: item
                    .get("html_url")
                    .and_then(|url| url.as_str())
                    .unwrap_or_default()
                    .to_string(),
                prerelease: item
                    .get("prerelease")
                    .and_then(|flag| flag.as_bool())
                    .unwrap_or(false),
                published_at: item
                    .get("published_at")
                    .and_then(|date| date.as_str())
                    .map(|date| date.to_string()),
                assets,
            })
        })
        .collect()
}

/// Pro sees every release the moment it is published; Free waits for the stable
/// one. GitHub returns newest first, so the first match wins.
pub fn pick_release(releases: &[Release], channel: Channel) -> Option<Release> {
    releases
        .iter()
        .find(|release| channel == Channel::Pro || !release.prerelease)
        .cloned()
}

pub fn pick_bundle(assets: &[Asset]) -> Option<Asset> {
    assets
        .iter()
        .find(|asset| {
            let name = asset.name.to_lowercase();
            name.ends_with(".zip") && name.contains("web")
        })
        .or_else(|| {
            assets
                .iter()
                .find(|asset| asset.name.to_lowercase().ends_with(".zip"))
        })
        .cloned()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    version_key(candidate) > version_key(current)
}

fn version_key(value: &str) -> (u64, u64, u64, bool) {
    let trimmed = value.trim().trim_start_matches('v');
    let (core, pre) = match trimmed.split_once('-') {
        Some((core, _)) => (core, true),
        None => (trimmed, false),
    };
    let mut parts = core.split('.').map(|part| {
        part.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        pre,
    )
}

/// Extracts into `target`, refusing entries that would escape it.
pub fn extract_zip(bytes: &[u8], target: &Path) -> Result<usize> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("bundle is not a zip")?;
    std::fs::create_dir_all(target)?;
    let mut written = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };
        let path = target.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut buffer = Vec::new();
        entry.read_to_end(&mut buffer)?;
        std::fs::write(&path, &buffer)?;
        written += 1;
    }
    if written == 0 {
        return Err(anyhow!("bundle was empty"));
    }
    Ok(written)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.into(),
            url: format!("https://example.test/{name}"),
            size: 10,
        }
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.1.1"));
    }

    #[test]
    fn pro_sees_prereleases_and_free_does_not() {
        let releases = vec![
            Release {
                version: "0.3.0".into(),
                tag: "v0.3.0".into(),
                notes: "beta".into(),
                url: String::new(),
                prerelease: true,
                published_at: None,
                assets: vec![],
            },
            Release {
                version: "0.2.0".into(),
                tag: "v0.2.0".into(),
                notes: "stable".into(),
                url: String::new(),
                prerelease: false,
                published_at: None,
                assets: vec![],
            },
        ];
        assert_eq!(pick_release(&releases, Channel::Pro).unwrap().version, "0.3.0");
        assert_eq!(pick_release(&releases, Channel::Free).unwrap().version, "0.2.0");
    }

    #[test]
    fn the_web_bundle_wins_over_the_installers() {
        let assets = vec![
            asset("Axo-setup.exe"),
            asset("axo-web-0.2.0.zip"),
            asset("other.zip"),
        ];
        assert_eq!(pick_bundle(&assets).unwrap().name, "axo-web-0.2.0.zip");
    }

    #[test]
    fn releases_parse_from_the_github_shape() {
        let payload = serde_json::json!([{
            "tag_name": "v0.2.0",
            "body": "notes",
            "html_url": "https://github.com/EXELYN404/axo-muse/releases/tag/v0.2.0",
            "prerelease": false,
            "published_at": "2026-12-27T00:00:00Z",
            "assets": [{"name": "axo-web-0.2.0.zip", "browser_download_url": "https://x/y.zip", "size": 12}]
        }]);
        let releases = parse_releases(&payload);
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].version, "0.2.0");
        assert_eq!(releases[0].assets[0].size, 12);
    }

    #[test]
    fn extraction_refuses_to_escape_the_target() {
        let mut buffer = Cursor::new(Vec::new());
        {
            use zip::write::SimpleFileOptions;
            let mut writer = zip::ZipWriter::new(&mut buffer);
            writer
                .start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut writer, b"nope").unwrap();
            writer.finish().unwrap();
        }
        let dir = std::env::temp_dir().join(format!("axo-zip-{}", now()));
        let bytes = buffer.into_inner();
        let files = extract_zip(&bytes, &dir).unwrap_err();
        assert!(files.to_string().contains("empty"));
        assert!(!dir.parent().unwrap().join("escape.txt").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
