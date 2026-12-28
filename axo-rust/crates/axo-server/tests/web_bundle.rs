//! An in-app update has to change what the shell actually loads.
//!
//! The engine serves the staged bundle, so these tests stage a zip exactly the
//! way `POST /api/updater/apply` does and then read the UI back over HTTP.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;

use axo_server::{router, AppState};
use axo_updater::{Channel, Updater};
use axo_workspace::Workspace;

struct Harness {
    app: Router,
    root: PathBuf,
    workspace: PathBuf,
}

fn harness(label: &str) -> Harness {
    let root = std::env::temp_dir().join(format!(
        "axo-web-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let workspace = Workspace::at(root.join("workspace"));
    workspace.ensure().unwrap();
    let path = workspace.root().to_path_buf();
    let state = AppState::new(root.join("cache"), workspace).unwrap();
    Harness {
        app: router(state),
        root,
        workspace: path,
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn get(app: &Router, uri: &str) -> (StatusCode, String, String) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|value| value.to_str().unwrap_or_default().to_string())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, String::from_utf8_lossy(&bytes).to_string())
}

fn bundle(version: &str) -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    {
        use zip::write::SimpleFileOptions;
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default();
        writer.start_file("index.html", options).unwrap();
        writer
            .write_all(format!("<!doctype html><title>Axo {version}</title><div id=\"root\"></div>").as_bytes())
            .unwrap();
        writer.start_file("assets/app.js", options).unwrap();
        writer
            .write_all(format!("console.log('axo {version}');").as_bytes())
            .unwrap();
        writer.finish().unwrap();
    }
    buffer.into_inner()
}

fn staged_dir(workspace: &Path) -> PathBuf {
    workspace.join(".updates")
}

#[tokio::test]
async fn the_engine_serves_nothing_until_a_bundle_is_staged() {
    let harness = harness("empty");
    let (status, _, _) = get(&harness.app, "/").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, body) = get(&harness.app, "/api/updater/active").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"serving\":\"bundled\""), "{body}");
}

#[tokio::test]
async fn a_staged_bundle_replaces_the_bundled_assets() {
    let harness = harness("staged");
    let updater = Updater::new(staged_dir(&harness.workspace));
    updater
        .stage_bytes("9.9.9", Channel::Pro, &bundle("9.9.9"))
        .unwrap();

    let (status, content_type, body) = get(&harness.app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/html"));
    assert!(body.contains("<title>Axo 9.9.9</title>"), "{body}");

    let (status, content_type, script) = get(&harness.app, "/assets/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/javascript"));
    assert!(script.contains("axo 9.9.9"), "{script}");

    // A client-side route falls back to the new index, not the old shell.
    let (status, _, body) = get(&harness.app, "/goals").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<title>Axo 9.9.9</title>"), "{body}");

    let (status, _, body) = get(&harness.app, "/api/updater/active").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"serving\":\"staged\""), "{body}");
    assert!(body.contains("9.9.9"), "{body}");
}

#[tokio::test]
async fn a_newer_bundle_wins_after_a_second_apply() {
    let harness = harness("upgrade");
    let updater = Updater::new(staged_dir(&harness.workspace));
    updater
        .stage_bytes("9.9.9", Channel::Pro, &bundle("9.9.9"))
        .unwrap();
    updater
        .stage_bytes("9.9.10", Channel::Free, &bundle("9.9.10"))
        .unwrap();

    let (_, _, body) = get(&harness.app, "/").await;
    assert!(body.contains("<title>Axo 9.9.10</title>"), "{body}");
    let (_, _, script) = get(&harness.app, "/assets/app.js").await;
    assert!(script.contains("axo 9.9.10"), "{script}");
}

#[tokio::test]
async fn a_bundle_without_index_html_is_not_used() {
    let harness = harness("broken");
    let target = staged_dir(&harness.workspace).join("8.8.8").join("web");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("orphan.js"), "console.log('orphan')").unwrap();
    std::fs::create_dir_all(staged_dir(&harness.workspace)).unwrap();
    std::fs::write(
        staged_dir(&harness.workspace).join("state.json"),
        serde_json::json!({
            "version": "8.8.8",
            "channel": "pro",
            "applied_at": 0,
            "path": target.display().to_string(),
            "files": 1,
            "bytes": 20
        })
        .to_string(),
    )
    .unwrap();

    let (status, _, _) = get(&harness.app, "/").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, _, body) = get(&harness.app, "/api/updater/active").await;
    assert!(body.contains("\"serving\":\"bundled\""), "{body}");
}

#[tokio::test]
async fn staging_rejects_a_zip_without_an_entry_point() {
    let harness = harness("reject");
    let updater = Updater::new(staged_dir(&harness.workspace));
    let mut buffer = Cursor::new(Vec::new());
    {
        use zip::write::SimpleFileOptions;
        let mut writer = zip::ZipWriter::new(&mut buffer);
        writer.start_file("readme.txt", SimpleFileOptions::default()).unwrap();
        writer.write_all(b"nothing to boot").unwrap();
        writer.finish().unwrap();
    }
    let error = updater
        .stage_bytes("1.0.0", Channel::Pro, &buffer.into_inner())
        .unwrap_err();
    assert!(error.to_string().contains("index.html"), "{error}");
}

#[tokio::test]
async fn traversal_cannot_reach_outside_the_bundle() {
    let harness = harness("traversal");
    let updater = Updater::new(staged_dir(&harness.workspace));
    updater
        .stage_bytes("9.9.9", Channel::Pro, &bundle("9.9.9"))
        .unwrap();
    let (status, _, _) = get(&harness.app, "/..%2F..%2Fstate.json").await;
    assert!(status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND);
}
