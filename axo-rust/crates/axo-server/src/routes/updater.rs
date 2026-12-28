//! In-app updater: channel-aware release checks and bundle staging.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use axo_updater::Channel;

use super::agent::spawn_ingestion;
use super::ApiError;
use crate::AppState;

const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize, Default)]
pub struct CheckQuery {
    #[serde(default)]
    pub channel: String,
}

pub async fn check(
    State(state): State<AppState>,
    Query(query): Query<CheckQuery>,
) -> Result<Json<Value>, ApiError> {
    let channel = Channel::parse(&query.channel);
    let check = state
        .updater
        .check(channel, CURRENT)
        .await
        .map_err(|error| ApiError::new(StatusCode::BAD_GATEWAY, format!("{error:#}")))?;
    Ok(Json(serde_json::to_value(check).unwrap_or_default()))
}

#[derive(Debug, Deserialize, Default)]
pub struct ApplyBody {
    #[serde(default)]
    pub channel: String,
}

/// Stages the newest web bundle and refreshes the skill catalog, so a reload of
/// the webview is enough to land the update without reinstalling anything.
pub async fn apply(
    State(state): State<AppState>,
    Json(body): Json<ApplyBody>,
) -> Result<Json<Value>, ApiError> {
    let channel = Channel::parse(&body.channel);
    let installed = state
        .updater
        .apply(channel, CURRENT)
        .await
        .map_err(|error| ApiError::new(StatusCode::BAD_GATEWAY, format!("{error:#}")))?;
    spawn_ingestion(&state, 3, 20);
    Ok(Json(json!({
        "ok": true,
        "installed": installed,
        "reload_required": true,
        "skills": state.skills.count(),
    })))
}

pub async fn staged(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "current": CURRENT,
        "installed": state.updater.state(),
        "web_dir": state
            .updater
            .staged_web_dir()
            .map(|path| path.display().to_string()),
    })))
}

/// What the shell should load: the staged bundle when the updater has one that
/// can boot, otherwise the assets the installer shipped.
pub async fn active(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let (serving, dir) = crate::web::serving(&state);
    Ok(Json(json!({
        "serving": serving,
        "current": CURRENT,
        "version": state.updater.state().map(|installed| installed.version),
        "web_dir": dir.map(|path| path.display().to_string()),
        "installed": state.updater.state(),
    })))
}
