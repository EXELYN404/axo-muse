//! Workspace files, approvals, and artifact screenshots.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

pub async fn projects(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let projects = state.workspace.projects()?;
    Ok(Json(json!({
        "root": state.workspace.root().display().to_string(),
        "projects": projects
    })))
}

pub async fn project(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let project = state
        .workspace
        .project(&name)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    Ok(Json(json!({ "name": project.name, "files": project.files })))
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    pub path: String,
}

pub async fn file_text(
    State(state): State<AppState>,
    Query(query): Query<PathQuery>,
) -> Result<Json<Value>, ApiError> {
    let content = state
        .workspace
        .read_text(&query.path)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    Ok(Json(json!({ "path": query.path, "content": content })))
}

/// Serves a workspace file inline so the UI can preview it.
pub async fn file_manifest(
    State(state): State<AppState>,
    Query(query): Query<PathQuery>,
) -> Result<Response, ApiError> {
    let path = state
        .workspace
        .safe_path(&query.path)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    let bytes = std::fs::read(&path).map_err(|error| ApiError::not_found(error.to_string()))?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type(&query.path))],
        Body::from(bytes),
    )
        .into_response())
}

pub async fn file_download(
    State(state): State<AppState>,
    Query(query): Query<PathQuery>,
) -> Result<Response, ApiError> {
    let path = state
        .workspace
        .safe_path(&query.path)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    let bytes = std::fs::read(&path).map_err(|error| ApiError::not_found(error.to_string()))?;
    let name = query.path.rsplit('/').next().unwrap_or("file").to_string();
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct ZipQuery {
    pub project: String,
}

pub async fn file_zip(
    State(state): State<AppState>,
    Query(query): Query<ZipQuery>,
) -> Result<Response, ApiError> {
    let bytes = state
        .workspace
        .zip_project(&query.project)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}.zip\"", query.project),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct ApproveBody {
    pub approve: bool,
}

pub async fn approve(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ApproveBody>,
) -> Result<Json<Value>, ApiError> {
    let written = state
        .engine
        .decide(&id, body.approve, &state.workspace)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    if !body.approve {
        return Ok(Json(json!({ "status": "denied" })));
    }
    let Some(path) = written else {
        return Ok(Json(json!({ "status": "approved" })));
    };
    let frame = preview_frame(&state, &path);
    Ok(Json(json!({
        "status": "approved",
        "path": path,
        "artifact": {
            "path": path,
            "title": path.rsplit('/').next().unwrap_or(&path),
            "kind": axo_agent::kind_for(&path),
            "frame": frame
        }
    })))
}

#[derive(Debug, Deserialize)]
pub struct ScreenshotQuery {
    pub path: String,
}

pub async fn screenshot(
    State(state): State<AppState>,
    Query(query): Query<ScreenshotQuery>,
) -> Result<Json<Value>, ApiError> {
    let path = state
        .workspace
        .safe_path(&query.path)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    let frame = axo_verifier::screenshot_data_url(
        &path,
        state.screenshot_width(),
        state.screenshot_height(),
        &state.preview_dir(),
    )
    .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(json!({ "path": query.path, "frame": frame })))
}

fn preview_frame(state: &AppState, path: &str) -> Option<String> {
    let absolute = state.workspace.safe_path(path).ok()?;
    axo_verifier::screenshot_data_url(
        &absolute,
        state.screenshot_width(),
        state.screenshot_height(),
        &state.preview_dir(),
    )
    .ok()
}

pub fn content_type(path: &str) -> String {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" | "htm" => "text/html; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "csv" => "text/csv; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    }
    .to_string()
}

pub fn data_url(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(format!(
        "data:{};base64,{}",
        content_type(path),
        B64.encode(bytes)
    ))
}
