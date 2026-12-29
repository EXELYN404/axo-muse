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

/// Fetch a page over HTTP and return its title and readable text. Used by the
/// built-in web view (Android and any device without a native engine) so
/// "Use this page in chat" works without a headless browser.
#[derive(Debug, Deserialize)]
pub struct FetchQuery {
    #[serde(default)]
    pub url: Option<String>,
}

pub async fn fetch(
    State(_state): State<AppState>,
    Query(query): Query<FetchQuery>,
) -> Result<Json<Value>, ApiError> {
    let url = axo_browser::normalize_url(query.url.as_deref().unwrap_or_default());
    let client = reqwest::Client::builder()
        .user_agent("Axo/0.1 (+https://github.com/EXELYN404/axo-muse)")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|error| ApiError::internal(format!("{error}")))?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|error| ApiError::internal(format!("{error}")))?;
    let body = response.text().await.unwrap_or_default();
    let title = extract_title(&body).unwrap_or_default();
    let text = strip_html(&body);
    let text = text.chars().take(24000).collect::<String>();
    Ok(Json(json!({ "url": url, "title": title, "text": text })))
}

fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open = html[start..].find('>')? + start + 1;
    let end = html[open..].to_ascii_lowercase().find("</title>")? + open;
    Some(html[open..end].trim().to_string())
}

fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut in_script = false;
    let mut in_style = false;
    let mut tag_buf = String::new();
    for ch in html.chars() {
        if in_tag {
            tag_buf.push(ch);
            if ch == '>' {
                let lower = tag_buf.to_ascii_lowercase();
                if lower.starts_with("script") {
                    in_script = true;
                } else if lower.starts_with("/script") {
                    in_script = false;
                } else if lower.starts_with("style") {
                    in_style = true;
                } else if lower.starts_with("/style") {
                    in_style = false;
                }
                in_tag = false;
                tag_buf.clear();
                out.push(' ');
            }
            continue;
        }
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if !in_script && !in_style {
            out.push(ch);
        }
    }
    // Collapse whitespace.
    let mut result = String::new();
    let mut prev_space = true;
    for ch in out.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                result.push(' ');
            }
            prev_space = true;
        } else {
            result.push(ch);
            prev_space = false;
        }
    }
    result.trim().to_string()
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
