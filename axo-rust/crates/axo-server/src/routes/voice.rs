//! Voice call bridge endpoints: Pipecat status, native fallback TTS, incoming triggers.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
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

/// Short voice names from Settings map to the Edge neural voices. A full name
/// such as `id-ID-GadisNeural` is also accepted.
pub fn neural_voice(choice: &str) -> &'static str {
    match choice.trim() {
        "ardi" | "id-ID-ArdiNeural" => "id-ID-ArdiNeural",
        "ava" | "en-US-AvaMultilingualNeural" => "en-US-AvaMultilingualNeural",
        _ => "id-ID-GadisNeural",
    }
}

/// Neural speech as MP3. The client plays the bytes; when the service is
/// unreachable it answers 503 and the client falls back to the device voice.
pub async fn tts(Json(body): Json<TtsBody>) -> Result<Response, ApiError> {
    let text = body.text.trim();
    if text.is_empty() {
        return Err(ApiError::bad_request("text is empty"));
    }
    let voice = neural_voice(&body.voice);
    let audio = axo_voice::synthesize(&text.chars().take(1200).collect::<String>(), voice)
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Neural voice is unavailable: {error}"),
            )
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, "audio/mpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        audio,
    )
        .into_response())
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


/// Recent openers, kept in memory so two calls in a row never start the same way.
fn recent_openers() -> &'static Mutex<VecDeque<String>> {
    static RECENT: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    RECENT.get_or_init(|| Mutex::new(VecDeque::new()))
}

#[derive(Debug, Deserialize, Default)]
pub struct OpeningBody {
    #[serde(default)]
    pub direction: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub language: String,
}

/// Write the first line of a call from real context: what Axo remembers, the
/// reason for an incoming call, and the openers it used recently. The model is
/// the only source; if it fails the caller gets an honest 503, never a canned
/// greeting that pretends to be one.
pub async fn opening(
    State(state): State<AppState>,
    Json(body): Json<OpeningBody>,
) -> Result<Response, ApiError> {
    let indonesian = body.language != "en";
    let facts = state
        .memory
        .list(6)
        .unwrap_or_default()
        .into_iter()
        .map(|fact| format!("- {} ({})", fact.body, fact.kind))
        .collect::<Vec<_>>();
    let recent = recent_openers()
        .lock()
        .map(|guard| guard.iter().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let incoming = body.direction == "incoming";
    let mut context = String::new();
    if !facts.is_empty() {
        context.push_str("What Axo remembers about the person:\n");
        context.push_str(&facts.join("\n"));
        context.push('\n');
    }
    if !body.reason.trim().is_empty() {
        context.push_str(&format!("Call reason: {}\n", body.reason.trim()));
    }
    if !body.title.trim().is_empty() {
        context.push_str(&format!("Call topic: {}\n", body.title.trim()));
    }
    if !recent.is_empty() {
        context.push_str("Do not repeat or closely echo these recent openers:\n");
        for line in recent.iter().rev().take(6) {
            context.push_str(&format!("- {line}\n"));
        }
    }
    let system = if indonesian {
        "Kamu Axo, asisten pribadi yang hangat di telepon. Tulis hanya kalimat pembuka panggilan, 1 sampai 2 kalimat pendek yang enak diucapkan. Pakai bahasa Indonesia yang natural. Jangan pakai markdown, daftar, emoji, atau tanda kutip. Jangan menyebut dirimu AI atau model. Kalimatnya harus terdengar seperti orang sungguhan yang menelepon, bukan sapaan template."
    } else {
        "You are Axo, a warm personal assistant on a phone call. Write only the opening line of the call, one or two short sentences that sound natural when spoken. Use natural English. No markdown, lists, emoji, or quotation marks. Do not call yourself an AI or a model. It must sound like a real person calling, not a template greeting."
    };
    let instruction = if incoming {
        if indonesian {
            "Panggilan ini dari Axo ke pengguna. Sebut alasan atau topiknya dengan singkat dan ajak dia bicara."
        } else {
            "Axo is calling the person. Mention the reason or topic briefly and invite them to talk."
        }
    } else if indonesian {
        "Pengguna baru menelepon Axo. Sambut dia dengan hangat dan tanyakan apa yang bisa dibantu."
    } else {
        "The person just called Axo. Greet them warmly and ask what they need."
    };
    let user = format!("{instruction}\n{context}");
    let reply = state
        .engine
        .complete(system, &user, 140)
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Opening line is unavailable: {error}"),
            )
        })?;
    let opening = reply
        .trim()
        .trim_matches(|c| c == '"' || c == '\u{201c}' || c == '\u{201d}')
        .replace('\n', " ")
        .trim()
        .chars()
        .take(400)
        .collect::<String>();
    if opening.is_empty() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The model returned an empty opening line".to_string(),
        ));
    }
    if let Ok(mut guard) = recent_openers().lock() {
        guard.push_back(opening.clone());
        while guard.len() > 8 {
            guard.pop_front();
        }
    }
    Ok(Json(json!({
        "ok": true,
        "opening": opening,
        "direction": if incoming { "incoming" } else { "outgoing" },
        "source": "model",
        "facts_used": facts.len(),
    }))
    .into_response())
}
