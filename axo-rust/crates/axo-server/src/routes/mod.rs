//! HTTP routes. Every handler answers JSON; chat answers server-sent events.

pub mod agent;
pub mod auth;
pub mod browser;
pub mod canvas;
pub mod companion;
pub mod memory;
pub mod chat;
pub mod subscription;
pub mod updater;
pub mod voice;
pub mod workspace;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::cors::CorsLayer;

use crate::AppState;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        Self::internal(format!("{error:#}"))
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(agent::health))
        .route("/api/freellmapi/status", get(agent::status))
        .route("/api/freellmapi/models", get(agent::models))
        .route("/api/freellmapi/keys", get(agent::keys).post(agent::add_key))
        .route("/api/freellmapi/keys/{id}", delete(agent::remove_key))
        .route("/api/freellmapi/config", post(agent::set_config))
        .route("/api/settings", get(agent::get_settings).post(agent::set_settings))
        .route("/api/skills", get(agent::search_skills))
        .route("/api/skills/status", get(agent::skills_status))
        .route("/api/skills/ingest", post(agent::ingest_skills))
        .route("/api/projects", get(workspace::projects))
        .route("/api/projects/{name}", get(workspace::project))
        .route("/api/files", get(workspace::file_text))
        .route("/api/files/manifest", get(workspace::file_manifest))
        .route("/api/files/download", get(workspace::file_download))
        .route("/api/files/zip", get(workspace::file_zip))
        .route("/api/canvas/revise", post(canvas::revise))
        .route("/api/companion/quick", post(companion::quick))
        .route("/api/memory", get(memory::list).post(memory::add))
        .route(
            "/api/memory/{id}",
            patch(memory::update).delete(memory::delete),
        )
        .route("/api/approvals/{id}", post(workspace::approve))
        .route("/api/verifier/screenshot", post(workspace::screenshot))
        .route("/api/voice/status", get(voice::status))
        .route("/api/voice/session", post(voice::session))
        .route("/api/voice/tts", post(voice::tts))
        .route("/api/voice/trigger-incoming", post(voice::trigger_incoming))
        .route("/api/voice/opening", post(voice::opening))
        .route("/api/browser/status", get(browser::status))
        .route("/api/browser/open", post(browser::open))
        .route("/api/browser/interact", post(browser::interact))
        .route("/api/browser/frame", get(browser::frame))
        .route("/api/browser/text", get(browser::text))
        .route("/api/browser/close", post(browser::close))
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/me", get(auth::me))
        .route("/api/subscription/status", get(subscription::status))
        .route(
            "/api/subscription/verify-trakteer",
            post(subscription::verify),
        )
        .route("/api/updater/check", get(updater::check))
        .route("/api/updater/apply", post(updater::apply))
        .route("/api/updater/staged", get(updater::staged))
        .route("/api/updater/active", get(updater::active))
        .route("/v1/chat", post(chat::chat))
        .route("/v1/chat/completions", post(chat::chat_completions))
        .route("/v1/models", get(agent::v1_models))
        // The staged web bundle, so an in-app update is what the shell loads.
        .route("/", get(crate::web::index))
        .route("/{*path}", get(crate::web::file))
        .with_state(state)
        .layer(CorsLayer::permissive())
}
