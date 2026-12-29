//! Engine, key, settings, and skill endpoints.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct SkillsQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default = "default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub ingest: bool,
}

fn default_limit() -> i64 {
    8
}

pub async fn health(State(state): State<AppState>) -> Json<Value> {
    let (strategy, mode) = state
        .engine
        .db()
        .config()
        .unwrap_or_else(|_| ("balanced".to_string(), "zero-setup".to_string()));
    let entries = state.skills.count();
    state.ingest_entries.store(entries, Ordering::SeqCst);
    Json(json!({
        "ok": true,
        "version": axo_agent::VERSION,
        "uptime_ms": state.started.elapsed().as_millis(),
        "engine": {
            "zero_setup": mode == "zero-setup",
            "providers": state.engine.status().map(|status| status.providers.len()).unwrap_or(0),
            "models": state.engine.db().count_models(),
            "strategy": strategy
        },
        "skills": { "entries": entries, "indexed": entries > 0 },
        "browser": {
            "engine": state.browser.engine()
                .or_else(|| state.browser.engines().first().copied())
                .map(|kind| kind.id())
                .unwrap_or("unavailable"),
            "engines": state.browser.engines().iter().map(|kind| kind.id()).collect::<Vec<_>>(),
            "sessions": state.browser.active()
        },
        "workspace": { "root": state.workspace.root().display().to_string() }
    }))
}

pub async fn status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let status = state.engine.status()?;
    Ok(Json(serde_json::to_value(status).unwrap_or_default()))
}

#[derive(Debug, Deserialize)]
pub struct ModelsQuery {
    #[serde(default = "default_models")]
    pub limit: i64,
}

fn default_models() -> i64 {
    50
}

pub async fn models(
    State(state): State<AppState>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<Value>, ApiError> {
    let models = state.engine.models(query.limit)?;
    Ok(Json(json!({ "models": models, "total": state.engine.db().count_models() })))
}

pub async fn v1_models(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let models = state.engine.models(200)?;
    let data: Vec<Value> = models
        .into_iter()
        .map(|model| {
            json!({
                "id": format!("{}/{}", model.platform, model.model_id),
                "object": "model",
                "owned_by": model.platform
            })
        })
        .collect();
    Ok(Json(json!({ "object": "list", "data": data })))
}

pub async fn keys(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "keys": state.engine.keys()? })))
}

#[derive(Debug, Deserialize)]
pub struct AddKeyBody {
    pub platform: String,
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model_id: String,
}

pub async fn add_key(
    State(state): State<AppState>,
    Json(body): Json<AddKeyBody>,
) -> Result<Json<Value>, ApiError> {
    let base_url = if body.base_url.trim().is_empty() {
        None
    } else {
        Some(body.base_url.as_str())
    };
    let model_id = if body.model_id.trim().is_empty() {
        None
    } else {
        Some(body.model_id.as_str())
    };
    let key = state
        .engine
        .add_key(&body.platform, &body.key, &body.label, base_url, model_id)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(json!({ "key": key })))
}

pub async fn remove_key(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let removed = state.engine.remove_key(id)?;
    if !removed {
        return Err(ApiError::not_found("that key does not exist"));
    }
    Ok(Json(json!({ "removed": true })))
}

#[derive(Debug, Deserialize)]
pub struct ConfigBody {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub strategy: String,
}

pub async fn set_config(
    State(state): State<AppState>,
    Json(body): Json<ConfigBody>,
) -> Result<Json<Value>, ApiError> {
    state.engine.set_config(&body.mode, &body.strategy)?;
    let (strategy, mode) = state.engine.db().config()?;
    Ok(Json(json!({ "mode": mode, "strategy": strategy })))
}

pub async fn get_settings(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "execution": state.engine.execution(),
        "engine": state.engine.status().map(|status| status.mode).unwrap_or_else(|_| "zero-setup".into())
    }))
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    pub execution: String,
}

pub async fn set_settings(
    State(state): State<AppState>,
    Json(body): Json<SettingsBody>,
) -> Result<Json<Value>, ApiError> {
    let execution = state.engine.set_execution(&body.execution)?;
    Ok(Json(json!({ "execution": execution })))
}

pub async fn search_skills(
    State(state): State<AppState>,
    Query(query): Query<SkillsQuery>,
) -> Result<Json<Value>, ApiError> {
    let result = state.skills.search(&query.q, query.limit)?;
    Ok(Json(serde_json::to_value(result).unwrap_or_default()))
}

pub async fn skills_status(State(state): State<AppState>) -> Json<Value> {
    let sources = state
        .skills
        .sources()
        .into_iter()
        .map(|(source, count)| json!({ "source": source, "entries": count }))
        .collect::<Vec<_>>();
    Json(json!({
        "entries": state.skills.count(),
        "running": state.ingest_running.load(Ordering::SeqCst),
        "sources": sources,
        "registry": state.skills.path().display().to_string()
    }))
}

/// Starts ingestion in the background if it is not already running.
pub fn spawn_ingestion(state: &AppState, topic_pages: u32, registry_pages: u32) {
    if state.ingest_running.swap(true, Ordering::SeqCst) {
        return;
    }
    let running = Arc::clone(&state.ingest_running);
    let skills = Arc::clone(&state.skills);
    let fetched = state.fetched_dir();
    let handle = state.skills.clone();
    tokio::spawn(async move {
        tracing::info!("starting skill ingestion");
        let report = axo_skill_loader::ingest::ingest_all(&skills, topic_pages, registry_pages).await;
        tracing::info!(added = report.added, entries = report.entries, "skill ingestion finished");
        tracing::info!(entries = handle.count(), "skill index is ready");
        let stored = axo_skill_loader::fetch::fetch_bodies(&skills, &fetched, 200).await;
        tracing::info!(stored, "cached SKILL.md bodies");
        running.store(false, Ordering::SeqCst);
    });
}

pub async fn ingest_skills(State(state): State<AppState>) -> Json<Value> {
    spawn_ingestion(&state, 5, 20);
    Json(json!({ "started": true, "entries": state.skills.count() }))
}
