//! Local run endpoints: snapshot with a directory lock, native Python/Bun jobs,
//! polling, stop, and save/discard finalization.

use std::process::Command;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::state::AppState;

pub async fn runtime(State(state): State<AppState>) -> Json<Value> {
    Json(json!(state.runner.runtime_info()))
}

#[derive(Debug, Deserialize)]
pub struct PrepareBody {
    pub project: String,
}

pub async fn prepare(
    State(state): State<AppState>,
    Json(body): Json<PrepareBody>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.runner.prepare(&body.project).map_err(|error| {
        let message = format!("{error:#}");
        if message.contains("already running") {
            ApiError::new(StatusCode::CONFLICT, message)
        } else if message.contains("invalid") || message.contains("does not exist") {
            ApiError::bad_request(message)
        } else {
            ApiError::internal(message)
        }
    })?;
    Ok(Json(json!(snapshot)))
}

#[derive(Debug, Deserialize)]
pub struct NativeBody {
    pub run_id: String,
    #[serde(default)]
    pub entry: Option<String>,
}

pub async fn native(
    State(state): State<AppState>,
    Json(body): Json<NativeBody>,
) -> Result<Json<Value>, ApiError> {
    let entry = body.entry.unwrap_or_else(|| "main.py".to_string());
    let view = state
        .runner
        .start_native(&body.run_id, &entry, None)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(json!(view)))
}

pub async fn job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let view = state
        .runner
        .job(&id)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    Ok(Json(json!(view)))
}

pub async fn stop(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let view = state
        .runner
        .stop(&id)
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    Ok(Json(json!(view)))
}

#[derive(Debug, Deserialize)]
pub struct FinalizeBody {
    pub run_id: String,
    pub action: String,
    #[serde(default)]
    pub files: Option<Vec<axo_runner::IncomingFile>>,
}

pub async fn finalize(
    State(state): State<AppState>,
    Json(body): Json<FinalizeBody>,
) -> Result<Json<Value>, ApiError> {
    let result = state
        .runner
        .finalize(&body.run_id, &body.action, body.files)
        .map_err(|error| {
            let message = format!("{error:#}");
            if message.contains("still active") {
                ApiError::new(StatusCode::CONFLICT, message)
            } else if message.contains("not prepared") {
                ApiError::not_found(message)
            } else {
                ApiError::bad_request(message)
            }
        })?;
    Ok(Json(json!(result)))
}

#[derive(Debug, Deserialize)]
pub struct TerminalBody {
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

pub async fn terminal(
    Json(body): Json<TerminalBody>,
) -> Result<Json<Value>, ApiError> {
    if body.command.trim().is_empty() {
        return Err(ApiError::bad_request("command is required".to_string()));
    }
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(&body.command);
    if let Some(cwd) = &body.cwd {
        cmd.current_dir(cwd);
    }
    let output = cmd.output().map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({
        "exitCode": output.status.code(),
        "stdout": String::from_utf8_lossy(&output.stdout),
        "stderr": String::from_utf8_lossy(&output.stderr),
    })))
}
