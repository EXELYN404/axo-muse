//! Screenshots an artifact after Axo writes it, so the reply can show the result.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

pub const DEFAULT_WIDTH: u32 = 1200;
pub const DEFAULT_HEIGHT: u32 = 800;

pub fn is_previewable(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref(),
        Some("html") | Some("htm") | Some("svg") | Some("pdf")
    )
}

fn file_url(path: &Path) -> Result<String> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("resolving {}", path.display()))?;
    Ok(format!("file://{}", canonical.display()))
}

/// Renders one page to PNG and returns the file path. Only HTML and SVG files
/// are rendered; other artifacts have no meaningful screenshot.
pub fn screenshot(path: &Path, width: u32, height: u32, out_dir: &Path) -> Result<PathBuf> {
    if !path.exists() {
        bail!("{} does not exist", path.display());
    }
    if !is_previewable(path) {
        bail!("only HTML and SVG artifacts can be previewed");
    }
    let binary = axo_browser::chromium_binary()
        .context("no Chromium binary found; install chromium or set AXO_CHROMIUM")?;
    fs::create_dir_all(out_dir)?;
    let shot = out_dir.join(format!("preview-{}.png", stamp(path)));
    let _ = fs::remove_file(&shot);
    let status = Command::new(binary)
        .args(["--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars"])
        .arg(format!("--window-size={width},{height}"))
        .arg("--virtual-time-budget=2500")
        .arg(format!("--screenshot={}", shot.display()))
        .arg(file_url(path)?)
        .status()
        .context("running Chromium for the preview")?;
    if !status.success() {
        bail!("Chromium could not render the preview");
    }
    for _ in 0..40 {
        if shot.exists() {
            return Ok(shot);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("the preview screenshot was not written")
}

/// The same render, returned as a data URL for the chat card.
pub fn screenshot_data_url(path: &Path, width: u32, height: u32, out_dir: &Path) -> Result<String> {
    let shot = screenshot(path, width, height, out_dir)?;
    let bytes = fs::read(&shot)?;
    Ok(format!("data:image/png;base64,{}", B64.encode(bytes)))
}

fn stamp(path: &Path) -> String {
    let modified = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("{modified}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_html_svg_and_pdf_are_previewable() {
        assert!(is_previewable(Path::new("a/index.html")));
        assert!(is_previewable(Path::new("a/diagram.SVG")));
        assert!(is_previewable(Path::new("a/report.pdf")));
        assert!(!is_previewable(Path::new("a/notes.md")));
        assert!(!is_previewable(Path::new("a/report.docx")));
    }

    #[test]
    fn refuses_non_previewable_and_missing_files() {
        let dir = std::env::temp_dir().join(format!("axo-verifier-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        fs::write(&notes, "# notes").unwrap();
        assert!(screenshot(&notes, 800, 600, &dir).is_err());
        assert!(screenshot(&dir.join("missing.html"), 800, 600, &dir).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn renders_a_page_when_chromium_is_available() {
        if axo_browser::chromium_binary().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("axo-verifier-shot-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        fs::write(&page, "<h1 style=\"font:48px sans-serif\">Axo</h1>").unwrap();
        let shot = screenshot(&page, 480, 320, &dir).unwrap();
        assert!(fs::metadata(&shot).unwrap().len() > 1000);
        let data = screenshot_data_url(&page, 480, 320, &dir).unwrap();
        assert!(data.starts_with("data:image/png;base64,"));
        let _ = fs::remove_dir_all(dir);
    }
}
