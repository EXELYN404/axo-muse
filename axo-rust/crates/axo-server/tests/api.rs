use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;

use axo_server::{router, AppState};
use axo_workspace::Workspace;

struct Harness {
    app: Router,
    root: std::path::PathBuf,
}

fn harness(label: &str) -> Harness {
    let root = std::env::temp_dir().join(format!(
        "axo-server-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let workspace = Workspace::at(root.join("workspace"));
    workspace.ensure().unwrap();
    let state = AppState::new(root.join("cache"), workspace).unwrap();
    Harness {
        app: router(state),
        root,
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(match body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn health_reports_the_engine() {
    let harness = harness("health");
    let (status, body) = call(&harness.app, "GET", "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["engine"]["models"].as_i64().unwrap() >= 539, true);
    assert_eq!(value["engine"]["zero_setup"], true);
    assert!(value["workspace"]["root"].as_str().unwrap().contains("workspace"));
}

#[tokio::test]
async fn status_lists_providers_and_routing_strategies() {
    let harness = harness("status");
    let (status, body) = call(&harness.app, "GET", "/api/freellmapi/status", None).await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["providers"].as_array().unwrap().len(), 9);
    assert_eq!(value["routing"].as_array().unwrap().len(), 4);
    assert_eq!(value["mode"], "zero-setup");
    assert!(value["potential_token_budget"].as_i64().unwrap() >= 7_000_000_000);
}

#[tokio::test]
async fn models_endpoint_pages_the_catalog() {
    let harness = harness("models");
    let (status, body) = call(&harness.app, "GET", "/api/freellmapi/models?limit=5", None).await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["models"].as_array().unwrap().len(), 5);
    assert!(value["total"].as_i64().unwrap() >= 539);
}

#[tokio::test]
async fn keys_are_added_listed_and_removed() {
    let harness = harness("keys");
    let (status, body) = call(
        &harness.app,
        "POST",
        "/api/freellmapi/keys",
        Some(serde_json::json!({ "platform": "groq", "key": "gsk_live_test_key", "label": "work" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let id = value["key"]["id"].as_i64().unwrap();
    assert_eq!(value["key"]["platform"], "groq");

    let (_, listed) = call(&harness.app, "GET", "/api/freellmapi/keys", None).await;
    assert!(listed.contains("gsk_live_test_key") == false);
    assert!(listed.contains("groq"));

    let (status, _) = call(&harness.app, "DELETE", &format!("/api/freellmapi/keys/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&harness.app, "DELETE", &format!("/api/freellmapi/keys/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_and_config_round_trip() {
    let harness = harness("settings");
    let (status, body) = call(
        &harness.app,
        "POST",
        "/api/settings",
        Some(serde_json::json!({ "execution": "auto" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("auto"));

    let (_, body) = call(
        &harness.app,
        "POST",
        "/api/freellmapi/config",
        Some(serde_json::json!({ "mode": "full", "strategy": "smartest" })),
    )
    .await;
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["strategy"], "smartest");
    assert_eq!(value["mode"], "full");
}

#[tokio::test]
async fn skills_search_answers_with_an_empty_index() {
    let harness = harness("skills");
    let (status, body) = call(&harness.app, "GET", "/api/skills?q=pdf%20forms&limit=5", None).await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["entries"].as_array().unwrap().len(), 0);
    assert_eq!(value["total"], 0);
    assert!(value["took_ms"].as_f64().unwrap() < 10.0);
}

#[tokio::test]
async fn projects_lists_visible_folders_only() {
    let harness = harness("projects");
    let workspace_root = harness.root.join("workspace");
    std::fs::create_dir_all(workspace_root.join("demo")).unwrap();
    std::fs::write(workspace_root.join("demo/index.html"), "<h1>hi</h1>").unwrap();
    std::fs::create_dir_all(workspace_root.join(".browser-profile")).unwrap();

    let (status, body) = call(&harness.app, "GET", "/api/projects", None).await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let projects = value["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["name"], "demo");

    let (status, body) = call(&harness.app, "GET", "/api/files?path=demo/index.html", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<h1>hi</h1>"));

    let (status, _) = call(&harness.app, "GET", "/api/files?path=../secrets", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn approving_an_unknown_batch_is_a_404() {
    let harness = harness("approvals");
    let (status, body) = call(
        &harness.app,
        "POST",
        "/api/approvals/does-not-exist",
        Some(serde_json::json!({ "approve": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("does not exist"));
}

#[tokio::test]
async fn chat_streams_an_error_without_a_message() {
    let harness = harness("chat");
    let (status, body) = call(
        &harness.app,
        "POST",
        "/v1/chat",
        Some(serde_json::json!({ "session_id": "s", "mode": "chat", "messages": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("event: error"), "{body}");
    assert!(body.contains("Send a message"));
}
