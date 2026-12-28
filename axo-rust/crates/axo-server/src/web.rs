//! Serves the web UI the updater staged.
//!
//! The Tauri shell ships a copy of `dist/` inside the binary. An in-app update
//! cannot rewrite that copy, so the engine serves the staged bundle instead and
//! the shell points the webview here. Order: the staged bundle, then
//! `AXO_WEB_DIR` for a desktop or development run, then nothing at all — the
//! shell keeps its own assets when the engine has no bundle to offer.

use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::AppState;

/// Where the engine reads the UI from, if anywhere.
pub fn web_root(state: &AppState) -> Option<PathBuf> {
    if let Some(dir) = state.updater.active_web_dir() {
        return Some(dir);
    }
    let configured = std::env::var("AXO_WEB_DIR").ok()?;
    if configured.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(configured);
    path.join("index.html").is_file().then_some(path)
}

/// `staged` means the updater owns the UI; `bundled` means the shell keeps the
/// assets it shipped with.
pub fn serving(state: &AppState) -> (&'static str, Option<PathBuf>) {
    match state.updater.active_web_dir() {
        Some(dir) => ("staged", Some(dir)),
        None => match web_root(state) {
            Some(dir) => ("external", Some(dir)),
            None => ("bundled", None),
        },
    }
}

pub async fn index(State(state): State<AppState>) -> Response {
    match web_root(&state) {
        Some(root) => serve_file(&root, &root.join("index.html")),
        None => no_bundle(),
    }
}

pub async fn file(State(state): State<AppState>, UrlPath(path): UrlPath<String>) -> Response {
    let Some(root) = web_root(&state) else {
        return no_bundle();
    };
    let Some(relative) = safe_relative(&path) else {
        return (StatusCode::BAD_REQUEST, "bad path").into_response();
    };
    let candidate = root.join(&relative);
    if candidate.is_file() {
        return serve_file(&root, &candidate);
    }
    // A client-side route such as `/goals` has no file; the app router handles
    // it once index.html boots.
    if relative.extension().is_none() {
        return serve_file(&root, &root.join("index.html"));
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

fn no_bundle() -> Response {
    (
        StatusCode::NOT_FOUND,
        "this engine serves no web bundle; the app keeps its bundled assets",
    )
        .into_response()
}

/// Only plain segments survive, so `..` cannot climb out of the bundle.
fn safe_relative(path: &str) -> Option<PathBuf> {
    // Axum hands over a capture without the leading slash; anything absolute is
    // a request that is trying to leave the bundle.
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') {
        return None;
    }
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => out.push(part),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn serve_file(root: &Path, path: &Path) -> Response {
    let Ok(bytes) = std::fs::read(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let relative = path.strip_prefix(root).unwrap_or(path);
    let content_type = content_type(relative);
    let cache = if relative.to_string_lossy().starts_with("assets") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
        ],
        Body::from(bytes),
    )
        .into_response()
}

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_is_refused() {
        assert!(safe_relative("../secrets").is_none());
        assert!(safe_relative("assets/../../secrets").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
    }

    #[test]
    fn a_plain_path_is_kept() {
        assert_eq!(
            safe_relative("assets/app.js"),
            Some(PathBuf::from("assets").join("app.js"))
        );
    }

    #[test]
    fn content_types_follow_the_extension() {
        assert!(content_type(Path::new("index.html")).starts_with("text/html"));
        assert!(content_type(Path::new("assets/app.js")).starts_with("text/javascript"));
        assert_eq!(content_type(Path::new("icon.svg")), "image/svg+xml");
    }
}
