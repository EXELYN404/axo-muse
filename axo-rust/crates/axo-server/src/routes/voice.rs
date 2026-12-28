//! Voice call bridge endpoints: Pipecat status, native fallback TTS, incoming triggers.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use axo_billing::VoiceGate;

use super::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct StatusQuery {
    #[serde(default)]
    pub pipecat_url: String,
}

pub async fn status(
    State(_state): State<AppState>,
    Query(query): Query<StatusQuery>,
) -> Result<Json<Value>, ApiError> {
    let url = if query.pipecat_url.trim().is_empty() {
        None
    } else {
        Some(query.pipecat_url.as_str())
    };
    let status = axo_voice::status(url).await;
    Ok(Json(serde_json::to_value(status).unwrap_or_default()))
}

/// Gate every call on the plan quota. Free gets three calls a day; Pro never
/// hits the cap. The UI turns a 402 into the upgrade prompt.
pub async fn session(State(state): State<AppState>) -> Result<Response, ApiError> {
    match state.billing.begin_voice_call()? {
        VoiceGate::Allowed { tier, remaining } => Ok(Json(json!({
            "ok": true,
            "tier": tier,
            "remaining": remaining,
        }))
        .into_response()),
        VoiceGate::Exhausted { limit, used } => Ok((
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({
                "error": format!("Free plan includes {limit} voice calls a day"),
                "tier": "free",
                "limit": limit,
                "used": used,
                "upgrade_url": axo_billing::CHECKOUT_URL,
            })),
        )
            .into_response()),
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct TtsBody {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub voice: String,
}

pub async fn tts(Json(body): Json<TtsBody>) -> Result<Json<Value>, ApiError> {
    // Native fallback: the client (WebAudio / Android) renders TTS locally.
    Ok(Json(json!({
        "ok": true,
        "mode": "native",
        "text": body.text,
        "voice": body.voice,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct TriggerIncomingBody {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub title: String,
}

pub async fn trigger_incoming(Json(body): Json<TriggerIncomingBody>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "triggered": true,
        "reason": body.reason,
        "title": body.title,
    })))
}
