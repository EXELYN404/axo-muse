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
    let files = state.workspace.root_files()?;
    Ok(Json(json!({
        "root": state.workspace.root().display().to_string(),
        "projects": projects,
        "files": files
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
pub struct ExportQuery {
    pub path: String,
    #[serde(default)]
    pub format: Option<String>,
}

/// Downloads a markdown document as a real document (`.docx` or `.pdf`) instead
/// of raw markdown source.
pub async fn file_export(
    State(state): State<AppState>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let ext = query
        .path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "md" | "markdown" | "txt") {
        return Err(ApiError::bad_request(
            "only markdown and text documents can be exported",
        ));
    }
    let content = state
        .workspace
        .read_text(&query.path)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    let format = query
        .format
        .unwrap_or_else(|| "docx".to_string())
        .trim()
        .to_ascii_lowercase();
    let (content_type, extension) = match format.as_str() {
        "docx" => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "docx",
        ),
        "pdf" => ("application/pdf", "pdf"),
        _ => return Err(ApiError::bad_request("format must be docx or pdf")),
    };
    let bytes = axo_agent::office::generate(&format!("export.{extension}"), &content)
        .ok_or_else(|| ApiError::bad_request("could not build the document"))?;
    let stem = query
        .path
        .rsplit('/')
        .next()
        .unwrap_or("document")
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or("document");
    let file_name = format!("{stem}.{extension}");
    let ascii_name: String = stem
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch } else { '_' })
        .collect();
    let ascii_name = if ascii_name.is_empty() {
        "document".to_string()
    } else {
        ascii_name
    };
    let encoded_name = percent_encoding::utf8_percent_encode(&file_name, percent_encoding::NON_ALPHANUMERIC);
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{ascii_name}.{extension}\"; filename*=UTF-8''{encoded_name}"
                ),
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
    let (frame, client_render, url) = preview_info(&state, &path);
    Ok(Json(json!({
        "status": "approved",
        "path": path,
        "artifact": {
            "path": path,
            "title": path.rsplit('/').next().unwrap_or(&path),
            "kind": axo_agent::kind_for(&path),
            "frame": frame,
            "clientRender": client_render,
            "url": url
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

fn preview_info(state: &AppState, path: &str) -> (Option<String>, Option<bool>, Option<String>) {
    let absolute = match state.workspace.safe_path(path) {
        Ok(value) => value,
        Err(_) => return (None, None, None),
    };
    let preview_dir = state.preview_dir();
    if axo_verifier::is_office(&absolute) {
        if axo_verifier::has_soffice() {
            let pdf_path = axo_verifier::convert_office_to_pdf(&absolute, &preview_dir).ok();
            let frame = pdf_path.as_ref().and_then(|pdf| {
                axo_verifier::screenshot_data_url(
                    pdf,
                    state.screenshot_width(),
                    state.screenshot_height(),
                    &preview_dir,
                )
                .ok()
            });
            (frame, None, None)
        } else {
            let url = Some(format!(
                "/api/files/manifest?path={}",
                percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC)
            ));
            (None, Some(true), url)
        }
    } else {
        let extension = absolute
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "md" | "markdown" | "pdf") {
            let url = Some(format!(
                "/api/files/manifest?path={}",
                percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC)
            ));
            return (None, Some(true), url);
        }
        let frame = axo_verifier::screenshot_data_url(
            &absolute,
            state.screenshot_width(),
            state.screenshot_height(),
            &preview_dir,
        )
        .ok();
        (frame, None, None)
    }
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
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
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

#[derive(Debug, Deserialize)]
pub struct TemplateBody {
    pub name: String,
    #[serde(default = "default_template")]
    pub template: String,
}

fn default_template() -> String {
    "web".to_string()
}

pub async fn create_template(
    State(state): State<AppState>,
    Json(body): Json<TemplateBody>,
) -> Result<Json<Value>, ApiError> {
    let name = body.name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(ApiError::bad_request("invalid project name".to_string()));
    }
    let files: &[(&str, &str)] = match body.template.as_str() {
        "python" => &[
            ("main.py", "def main():\n    print(\"Hello from Axo\")\n\nif __name__ == \"__main__\":\n    main()\n"),
            ("README.md", "# Python project\n\nRun `main.py`.\n"),
        ],
        "docs" => &[
            ("README.md", "# Document\n\nWrite here.\n"),
            ("notes.md", "## Notes\n\n- \n"),
        ],
        _ => &[
            ("index.html", "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Axo</title></head><body><h1>Hello</h1></body></html>\n"),
            ("main.js", "console.log(\"Hello from Axo\");\n"),
            ("README.md", "# Web project\n\nOpen index.html.\n"),
        ],
    };
    for (path, content) in files {
        let relative = format!("{name}/{path}");
        state
            .workspace
            .write(&relative, content)
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    }
    Ok(Json(json!({ "name": name, "template": body.template, "files": files.len() })))
}
