//! The interactive browser: open, interact, frame, close.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct OpenBody {
    #[serde(default)]
    pub url: String,
}

/// Which engine renders the Browser tab, for its badge.
pub async fn status(State(state): State<AppState>) -> Json<Value> {
    let available = state.browser.engines();
    let live = state.browser.engine();
    Json(json!({
        "engine": live.map(|kind| kind.id()),
        "label": live.or(available.first().copied())
            .map(|kind| kind.label())
            .unwrap_or("Unavailable"),
        "stealth": available.contains(&axo_browser::EngineKind::ObscuraStealth),
        "available": available
            .iter()
            .map(|kind| json!({ "id": kind.id(), "label": kind.label() }))
            .collect::<Vec<_>>(),
        "profile": state.browser.profile().display().to_string(),
    }))
}

pub async fn open(
    State(state): State<AppState>,
    Json(body): Json<OpenBody>,
) -> Result<Json<Value>, ApiError> {
    if !state.browser.is_available() {
        return Err(ApiError::internal(
            "no browser engine on this device: add Obscura to .build/obscura or install Chromium",
        ));
    }
    let url = if body.url.trim().is_empty() {
        "https://example.com"
    } else {
        body.url.trim()
    };
    let page = state
        .browser
        .open(url)
        .await
        .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    Ok(Json(payload(&state, &page.session, false).await))
}

#[derive(Debug, Deserialize)]
pub struct InteractBody {
    #[serde(default)]
    pub id: Option<String>,
    pub action: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub delta_y: Option<f64>,
    #[serde(default)]
    #[allow(non_snake_case)] // the web client sends wheel deltas as `deltaY`
    pub deltaY: Option<f64>,
    #[serde(default)]
    pub url: Option<String>,
}

pub async fn interact(
    State(state): State<AppState>,
    Json(body): Json<InteractBody>,
) -> Result<Json<Value>, ApiError> {
    let session = state
        .browser
        .browser(body.id.as_deref())
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    let interaction = axo_browser::Interaction {
        session: Some(session.id.clone()),
        action: body.action.clone(),
        x: body.x,
        y: body.y,
        text: body.text.clone(),
        key: body.key.clone(),
        delta_y: body.delta_y.or(body.deltaY),
        url: body.url.clone(),
    };
    session
        .interact(&interaction)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(Json(payload(&state, &session.id, true).await))
}

#[derive(Debug, Deserialize)]
pub struct FrameQuery {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

pub async fn frame(
    State(state): State<AppState>,
    Query(query): Query<FrameQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = state
        .browser
        .browser(query.id.as_deref())
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    if let (Some(width), Some(height)) = (query.width, query.height) {
        let _ = session.resize(width, height).await;
    }
    Ok(Json(payload(&state, &session.id, true).await))
}

#[derive(Debug, Deserialize)]
pub struct CloseBody {
    #[serde(default)]
    pub id: Option<String>,
}

pub async fn close(
    State(state): State<AppState>,
    Json(_body): Json<CloseBody>,
) -> Result<Json<Value>, ApiError> {
    state.browser.close();
    Ok(Json(json!({ "closed": true, "sessions": state.browser.active() })))
}

#[derive(Debug, Deserialize)]
pub struct TextQuery {
    #[serde(default)]
    pub id: Option<String>,
}

/// Plain text of the live page, used by "Use This Page in Chat".
pub async fn text(
    State(state): State<AppState>,
    Query(query): Query<TextQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = state
        .browser
        .browser(query.id.as_deref())
        .map_err(|error| ApiError::not_found(format!("{error:#}")))?;
    let page = session
        .state()
        .await
        .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    let text = session
        .text()
        .await
        .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    Ok(Json(json!({
        "id": session.id,
        "url": page.url,
        "title": page.title,
        "text": text
    })))
}

/// The exact shape the UI renders: identity, history flags, viewport, and frame.
async fn payload(state: &AppState, id: &str, with_frame: bool) -> Value {
    let Ok(session) = state.browser.browser(Some(id)) else {
        return json!({ "id": id, "url": "", "title": "", "can_back": false,
                       "can_forward": false, "loading": false, "width": 0, "height": 0 });
    };
    let page = session.state().await.unwrap_or(axo_browser::PageState {
        session: id.to_string(),
        url: String::new(),
        title: String::new(),
    });
    let frame = if with_frame {
        Arc::new(session.frame().await.ok()).as_ref().clone()
    } else {
        None
    };
    json!({
        "id": id,
        "url": page.url,
        "title": page.title,
        "can_back": session.can_back(),
        "can_forward": session.can_forward(),
        "loading": false,
        "frame": frame,
        "width": session.width(),
        "height": session.height()
    })
}
