//! The memory vault: what Axo keeps about this person, on this device.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AddBody {
    pub body: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateBody {
    pub body: String,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = query.limit.unwrap_or(100);
    let facts = if query.q.trim().is_empty() {
        state.memory.list(limit)
    } else {
        state.memory.search(&query.q, limit)
    }
    .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    Ok(Json(json!({
        "facts": facts,
        "count": state.memory.count().unwrap_or(0),
    })))
}

pub async fn add(
    State(state): State<AppState>,
    Json(body): Json<AddBody>,
) -> Result<Json<Value>, ApiError> {
    let kind = if body.kind.trim().is_empty() {
        "fact".to_string()
    } else {
        body.kind.trim().to_string()
    };
    let fact = state
        .memory
        .add(&body.body, &kind, "manual", None)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(json!({ "fact": fact })))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateBody>,
) -> Result<Json<Value>, ApiError> {
    match state.memory.update(&id, &body.body) {
        Ok(Some(fact)) => Ok(Json(json!({ "fact": fact }))),
        Ok(None) => Err(ApiError::not_found("that memory no longer exists")),
        Err(error) => Err(ApiError::bad_request(format!("{error:#}"))),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match state.memory.delete(&id) {
        Ok(true) => Ok(Json(json!({ "ok": true }))),
        Ok(false) => Err(ApiError::not_found("that memory no longer exists")),
        Err(error) => Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{error:#}"),
        )),
    }
}
